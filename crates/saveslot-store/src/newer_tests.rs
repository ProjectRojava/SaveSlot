use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use saveslot_core::external_tool::ExternalTool;
use saveslot_core::keymap::{Catalogue, Os};
use saveslot_core::run_config::{RunConfig, Script, SourceRef};
use saveslot_core::virtual_schema::VirtualSchema;
use uuid::Uuid;

use super::*;
use crate::{DiagramState, LocalDb, Store, StoreError, UserSettings, WorkspaceUser};

/// In the order they are listed.
const FILES: [&str; 9] = [
    "settings.toml",
    "keymap.toml",
    "connections.toml",
    "virtual.toml",
    "diagrams.toml",
    "workspaces.toml",
    "run.toml",
    "tools.toml",
    "saveslot.db",
];

static NO_COMMANDS: Catalogue = Catalogue {
    commands: &[],
    aliases: &[],
    meant: &[],
};

fn store() -> (tempfile::TempDir, Store) {
    let d = tempfile::tempdir().unwrap();
    let s = Store::new(d.path().join("cfg"), d.path().join("data"));
    (d, s)
}

fn path(s: &Store, name: &str) -> PathBuf {
    if name == "saveslot.db" {
        s.data_dir.join(name)
    } else {
        s.config_dir.join(name)
    }
}

fn a_diagram() -> DiagramState {
    DiagramState {
        detail: "keys".into(),
        ..DiagramState::default()
    }
}

fn a_run_configuration() -> RunConfig {
    RunConfig {
        id: Uuid::nil(),
        name: "Report".into(),
        script: Script::File(std::env::temp_dir().join("a.sql")),
        source: SourceRef::Computer(Uuid::nil()),
        workspace: None,
        database: None,
        schema: None,
        transactions: None,
        stop_on_error: true,
        values: BTreeMap::new(),
    }
}

fn a_tool() -> ExternalTool {
    ExternalTool {
        name: "Lint".into(),
        program: "lint".into(),
        ..ExternalTool::default()
    }
}

/// Every file, as this version saves it.
fn save_all(s: &Store) {
    s.save_settings(&UserSettings::default()).unwrap();
    s.change_keymap(Os::Linux, &NO_COMMANDS, |_| {}).unwrap();
    s.save_connections(&[], &[]).unwrap();
    s.save_virtual(Uuid::nil(), &VirtualSchema::default())
        .unwrap();
    s.save_diagram(Uuid::nil(), "all", &a_diagram()).unwrap();
    s.save_workspace_user(Uuid::nil(), &WorkspaceUser::default())
        .unwrap();
    s.change_run_configs(|doc| doc.set(&a_run_configuration()))
        .unwrap();
    s.change_tools(|doc| doc.set(None, &a_tool())).unwrap();
    let (db, note) = s.open_db();
    assert_eq!(note, None);
    db.kv_set("layout", "a").unwrap();
}

/// Give `name` a format one above what this version reads, as a newer SaveSlot would, needing
/// 0.11.0.
fn make_newer(s: &Store, name: &str) {
    let path = path(s, name);
    if name == "saveslot.db" {
        let c = Connection::open(&path).unwrap();
        let version: i64 = c
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        c.execute_batch(&format!(
            "PRAGMA user_version = {}; INSERT OR REPLACE INTO kv VALUES ('needs', '0.11.0');",
            version + 1
        ))
        .unwrap();
    } else {
        let mut doc: toml::Table = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        let version = match name {
            // Written in an older format than the newest one read, when that one holds it all.
            "connections.toml" => crate::connections::CONNECTIONS_VERSION.into(),
            _ => doc["version"].as_integer().unwrap(),
        };
        doc.insert("version".into(), (version + 1).into());
        doc.insert("needs".into(), "0.11.0".into());
        fs::write(&path, toml::to_string(&doc).unwrap()).unwrap();
    }
}

/// Every file of a folder and its content.
fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            (
                e.file_name().to_string_lossy().into_owned(),
                fs::read(e.path()).unwrap(),
            )
        })
        .collect()
}

fn newer(s: &Store, name: &'static str, needs: Option<&str>) -> NewerFile {
    NewerFile {
        name,
        path: path(s, name),
        needs: needs.map(str::to_owned),
    }
}

#[test]
fn each_newer_file_is_found_and_left_byte_for_byte() {
    for name in FILES {
        let (_d, s) = store();
        save_all(&s);
        make_newer(&s, name);
        let before = (snapshot(&s.config_dir), snapshot(&s.data_dir));
        assert_eq!(s.newer_files(), [newer(&s, name, Some("0.11.0"))]);
        let after = (snapshot(&s.config_dir), snapshot(&s.data_dir));
        assert!(before == after, "{name}: a file was changed or added");
    }
}

#[test]
fn every_newer_file_is_listed() {
    let (_d, s) = store();
    save_all(&s);
    for name in FILES {
        make_newer(&s, name);
    }
    let names: Vec<_> = s.newer_files().into_iter().map(|f| f.name).collect();
    assert_eq!(names, FILES);
}

#[test]
fn a_newer_file_this_version_cannot_parse_is_newer_not_damaged() {
    let (_d, s) = store();
    fs::create_dir_all(&s.config_dir).unwrap();
    fs::write(
        path(&s, "connections.toml"),
        "version = 99\nconnections = \"text\"\n",
    )
    .unwrap();
    assert_eq!(s.newer_files(), [newer(&s, "connections.toml", None)]);
}

#[test]
fn a_newer_database_with_changes_only_in_its_log_is_found() {
    let (_d, s) = store();
    save_all(&s);
    let file = path(&s, "saveslot.db");
    let writer = Connection::open(&file).unwrap();
    writer
        .execute_batch(
            "PRAGMA wal_autocheckpoint = 0;
             PRAGMA user_version = 99;
             INSERT OR REPLACE INTO kv VALUES ('needs', '0.11.0');",
        )
        .unwrap();
    // The file itself still holds the old format number.
    let bytes = fs::read(&file).unwrap();
    assert_ne!(bytes[60..64], 99u32.to_be_bytes());
    assert_eq!(s.newer_files(), [newer(&s, "saveslot.db", Some("0.11.0"))]);
}

#[test]
fn a_database_in_a_folder_with_special_characters_is_checked() {
    let d = tempfile::tempdir().unwrap();
    let odd = d.path().join("50% of #1 é");
    let s = Store::new(odd.join("cfg"), odd.join("data"));
    save_all(&s);
    make_newer(&s, "saveslot.db");
    assert_eq!(s.newer_files(), [newer(&s, "saveslot.db", Some("0.11.0"))]);
}

#[test]
fn files_of_this_version_are_not_newer() {
    let (_d, s) = store();
    save_all(&s);
    assert_eq!(s.newer_files(), []);
}

#[test]
fn a_first_start_finds_nothing_and_creates_nothing() {
    let (_d, s) = store();
    assert_eq!(s.newer_files(), []);
    assert!(!s.config_dir.exists() && !s.data_dir.exists());
}

#[test]
fn older_and_damaged_files_are_not_newer() {
    for text in ["version = 1\n", "version = \"3\"\n", "= nope", ""] {
        let (_d, s) = store();
        fs::create_dir_all(&s.config_dir).unwrap();
        for name in &FILES[..6] {
            fs::write(path(&s, name), text).unwrap();
        }
        assert_eq!(s.newer_files(), [], "{text:?}");
    }
    for bytes in [vec![0xAB; 20_000], vec![], b"SQLite format 3\0".to_vec()] {
        let (_d, s) = store();
        fs::create_dir_all(&s.data_dir).unwrap();
        fs::write(path(&s, "saveslot.db"), bytes).unwrap();
        assert_eq!(s.newer_files(), []);
    }
}

#[test]
fn a_needs_value_that_is_not_a_version_is_ignored() {
    let (_d, s) = store();
    fs::create_dir_all(&s.config_dir).unwrap();
    for needs in [
        "11".to_owned(),
        "\"<b>x</b>\"".into(),
        format!("\"{}\"", "1".repeat(100)),
        "\"\"".into(),
    ] {
        fs::write(
            path(&s, "settings.toml"),
            format!("version = 99\nneeds = {needs}\n"),
        )
        .unwrap();
        assert_eq!(
            s.newer_files(),
            [newer(&s, "settings.toml", None)],
            "{needs}"
        );
    }
}

#[test]
fn saving_over_a_file_that_became_newer_fails_and_changes_nothing() {
    let (_d, s) = store();
    save_all(&s);
    let (db, _) = s.open_db();
    for name in FILES {
        make_newer(&s, name);
    }
    let before = snapshot(&s.config_dir);
    let results = [
        s.save_settings(&UserSettings::default()),
        s.change_keymap(Os::Linux, &NO_COMMANDS, |_| {}).map(|_| ()),
        s.save_connections(&[], &[]),
        s.save_virtual(Uuid::nil(), &VirtualSchema::default()),
        s.save_diagram(Uuid::nil(), "all", &a_diagram()),
        s.save_workspace_user(Uuid::nil(), &WorkspaceUser::default()),
        s.change_run_configs(|doc| doc.remove(Uuid::nil())),
        s.change_tools(|doc| doc.remove("Lint")),
        db.kv_set("layout", "b"),
    ];
    for (name, result) in FILES.into_iter().zip(results) {
        match result {
            // Not the path: SQLite reports the database's with links resolved.
            Err(StoreError::Newer(file)) => {
                assert_eq!((file.name, file.needs.as_deref()), (name, Some("0.11.0")));
            }
            other => panic!("{name}: {other:?}"),
        }
    }
    assert!(before == snapshot(&s.config_dir), "a file was changed");
    let layout: String = Connection::open(path(&s, "saveslot.db"))
        .unwrap()
        .query_row("SELECT value FROM kv WHERE key = 'layout'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(layout, "a");
}

#[test]
fn loading_a_file_that_became_newer_does_not_set_it_aside() {
    let (_d, s) = store();
    save_all(&s);
    for name in FILES {
        make_newer(&s, name);
    }
    let before = (snapshot(&s.config_dir), snapshot(&s.data_dir));
    let settings = s.load_settings();
    assert_eq!(settings.settings, UserSettings::default());
    let connections = s.load_connections();
    assert_eq!(connections.profiles, []);
    let (_, in_virtual) = s.load_virtual(Uuid::nil());
    let (diagram, in_diagrams) = s.load_diagram(Uuid::nil(), "all");
    assert_eq!(diagram, DiagramState::default());
    s.load_workspace_user(Uuid::nil());
    let (db, in_db) = s.open_db();
    db.kv_set("layout", "b")
        .expect("a database in memory takes over");
    for notice in [
        settings.notice,
        connections.notice,
        in_virtual,
        in_diagrams,
        in_db,
    ] {
        let notice = notice.expect("the user is told");
        assert!(
            notice.contains("a newer SaveSlot") && notice.contains("0.11.0"),
            "{notice}"
        );
    }
    let after = (snapshot(&s.config_dir), snapshot(&s.data_dir));
    assert!(before == after, "a file was changed, renamed or added");
}

#[test]
fn saved_files_say_which_release_they_need() {
    let (_d, s) = store();
    // The file a first start writes, before anything is saved.
    s.load_settings();
    let needs = |name: &str| {
        let doc: toml::Table =
            toml::from_str(&fs::read_to_string(path(&s, name)).unwrap()).unwrap();
        doc.get("needs").and_then(|v| v.as_str()).map(str::to_owned)
    };
    assert_eq!(needs("settings.toml").as_deref(), Some("0.8.0"));
    save_all(&s);
    for (name, release) in [
        ("settings.toml", "0.8.0"),
        ("connections.toml", "0.10.0"),
        ("virtual.toml", "0.7.0"),
        ("diagrams.toml", "0.7.0"),
        ("workspaces.toml", "0.9.0"),
    ] {
        assert_eq!(needs(name).as_deref(), Some(release), "{name}");
    }
    assert_eq!(s.open_db().0.kv_get("needs").as_deref(), Some("0.9.0"));
    // Settings saved from nothing, not merged into a file that was there.
    fs::remove_file(path(&s, "settings.toml")).unwrap();
    s.save_settings(&UserSettings::default()).unwrap();
    assert_eq!(needs("settings.toml").as_deref(), Some("0.8.0"));
}

#[test]
fn databases_of_earlier_releases_get_the_release_they_need() {
    for release in ["0.3.0", "0.9.0"] {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("saveslot.db");
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/releases")
                .join(release)
                .join("data/saveslot.db"),
            &file,
        )
        .unwrap();
        let (db, note) = LocalDb::open(&file);
        assert_eq!(note, None);
        assert_eq!(db.kv_get("needs").as_deref(), Some("0.9.0"), "{release}");
    }
}
