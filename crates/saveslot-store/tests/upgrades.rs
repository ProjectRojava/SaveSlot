//! Files as each tagged release wrote them (`fixtures/write_fixture.rs`) open in this version with
//! nothing lost. 0.1 and 0.2 have no tag; the database format before 0.3 is covered by the
//! migration tests in `db.rs`.
//!
//! `fixtures/v0.10` holds an example of every file SaveSlot keeps, with every setting changed
//! (ADR-107). What this crate reads is checked here, the rest in `saveslot-app`.

use std::fs;
use std::path::Path;

use saveslot_core::ConnectionProfile;
use saveslot_core::keymap::{Catalogue, KeymapFile, Os};
use saveslot_store::{
    Draft, DraftStore, FileHistory, FilterHistory, HistoryEntry, HistoryQuery, LocalDb, ParamStore,
    RoutineVersions, SnapshotReason, Store, open_workspace,
};
use toml::Value;

const RELEASES: [&str; 7] = [
    "0.3.0", "0.4.0", "0.5.0", "0.6.0", "0.7.0", "0.8.0", "0.9.0",
];
const PROFILE: &str = "6f1b0f9e-0000-4000-8000-000000000001";

static NO_COMMANDS: Catalogue = Catalogue {
    commands: &[],
    aliases: &[],
    meant: &[],
};

/// A store on a copy of what `release` wrote.
fn copy_of(release: &str) -> (tempfile::TempDir, Store) {
    let from = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/releases")
        .join(release);
    let dir = tempfile::tempdir().unwrap();
    for file in [
        "config/settings.toml",
        "config/connections.toml",
        "data/saveslot.db",
    ] {
        let to = dir.path().join(file);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::copy(from.join(file), to).unwrap_or_else(|e| panic!("{release}/{file}: {e}"));
    }
    let store = Store::new(dir.path().join("config"), dir.path().join("data"));
    (dir, store)
}

fn names(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn files_of_every_release_open_with_nothing_lost() {
    let current = LocalDb::open_in_memory().schema_version();
    for release in RELEASES {
        let (_dir, store) = copy_of(release);

        // In the order of `main`. The themes are left out: 0.8 changed the default (ADR-081).
        let loaded = store.load_settings();
        assert_eq!(loaded.notice, None, "{release}");
        let data = &loaded.settings.data;
        assert_eq!(
            (
                data.page_size,
                data.null_text.as_str(),
                data.timezone.as_str()
            ),
            (250, "(none)", "Europe/Berlin"),
            "{release}"
        );

        assert!(loaded.settings.keybindings.is_empty(), "{release}");
        let keymap = store.load_keymap(Os::current(), &NO_COMMANDS);
        assert_eq!((keymap.file, keymap.notice), (KeymapFile::default(), None));

        let (db, note) = store.open_db();
        assert_eq!(note, None, "{release}");
        assert_eq!(db.schema_version(), current, "{release}");
        // Found through the search index, which has to survive too.
        let query = HistoryQuery {
            text: "orders".into(),
            ..HistoryQuery::default()
        };
        assert_eq!(
            store.history(db.clone(), 1000).find(&query),
            [HistoryEntry {
                ts: 1_700_000_000,
                profile_id: PROFILE.into(),
                database: "shop".into(),
                sql: "SELECT * FROM orders".into(),
                duration_ms: 12,
                outcome: "ok".into(),
                rows: Some(3),
                truncated: false,
            }],
            "{release}"
        );
        assert_eq!(
            DraftStore::new(db).load(PROFILE).unwrap(),
            [Draft {
                profile_id: PROFILE.into(),
                slot: 1,
                database: "shop".into(),
                title: "Console 1".into(),
                text: "SELECT 'draft';".into(),
                caret: 7,
            }],
            "{release}"
        );

        let loaded = store.load_connections();
        assert_eq!(loaded.notice, None, "{release}");
        let mut shop = ConnectionProfile::new("Shop");
        shop.id = PROFILE.parse().unwrap();
        shop.host = "db.example".into();
        shop.port = 5433;
        shop.database = "shop".into();
        shop.user = "app".into();
        shop.folder = Some("Prod/EU".into());
        assert_eq!(loaded.profiles, [shop], "{release}");

        for name in names(&store.config_dir)
            .into_iter()
            .chain(names(&store.data_dir))
        {
            assert!(
                !name.contains(".corrupt-"),
                "{release}: {name} was set aside"
            );
        }
    }
}

/// Whether everything in `old` is in `new` too. The format's own number and additions may differ.
fn keeps(old: &Value, new: &Value, at: &str, lost: &mut Vec<String>) {
    match (old, new) {
        (Value::Table(old), Value::Table(new)) => {
            for (key, value) in old {
                let at = format!("{at}/{key}");
                match new.get(key) {
                    _ if at == "/version" || at == "/needs" => {}
                    Some(new) => keeps(value, new, &at, lost),
                    None => lost.push(at),
                }
            }
        }
        (Value::Array(old), Value::Array(new)) if old.len() == new.len() => {
            for (i, (old, new)) in old.iter().zip(new).enumerate() {
                keeps(old, new, &format!("{at}/{i}"), lost);
            }
        }
        _ if old == new => {}
        _ => lost.push(format!("{at}: {old} became {new}")),
    }
}

/// A copy of the examples, so that opening them cannot change them.
fn examples() -> (tempfile::TempDir, Store) {
    fn copy(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for entry in fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let to = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy(&entry.path(), &to);
            } else {
                fs::copy(entry.path(), to).unwrap();
            }
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/v0.10");
    copy(&from, dir.path());
    if cfg!(windows) {
        // Written on a Mac. A path without a drive is no full path here, so the run would rightly
        // be left out; v0.10 on Windows writes one with a drive.
        let run = dir.path().join("config/run.toml");
        let text = fs::read_to_string(&run).unwrap();
        assert!(text.contains("\"/work/"), "{text}");
        fs::write(&run, text.replace("\"/work/", "\"C:/work/")).unwrap();
    }
    let store = Store::new(dir.path().join("config"), dir.path().join("data"));
    (dir, store)
}

fn file(path: &Path) -> Value {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    Value::Table(text.parse().unwrap())
}

const SHOP: &str = "6f1b0f9e-0000-4000-8000-000000000001";
const TEAM: &str = "6f1b0f9e-0000-4000-8000-000000000007";

#[test]
fn every_setting_and_connection_of_v0_10_is_read() {
    let (dir, store) = examples();
    let again = Store::new(dir.path().join("again"), dir.path().join("again-data"));
    let mut lost = Vec::new();

    let settings = store.load_settings();
    assert_eq!(settings.notice, None);
    again.save_settings(&settings.settings).unwrap();
    let connections = store.load_connections();
    assert_eq!(connections.notice, None);
    assert_eq!(connections.profiles.len(), 6);
    again
        .save_connections(&connections.profiles, &connections.folders)
        .unwrap();
    for name in ["settings.toml", "connections.toml"] {
        let old = file(&store.config_dir.join(name));
        keeps(&old, &file(&again.config_dir.join(name)), "", &mut lost);
    }
    assert_eq!(lost, [""; 0]);
}

#[test]
fn what_v0_10_keeps_beside_the_settings_is_read() {
    let (_dir, store) = examples();
    let tools = store.load_tools();
    assert_eq!(tools.notes, [""; 0]);
    let names: Vec<_> = tools.tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["Format", "Lint"]);
    assert_eq!(tools.tools[0].arguments[1], "--host=$DATASOURCE_HOST");
    assert_eq!(tools.tools[0].folder, "$FILE_DIR");

    let runs = store.load_run_configs();
    assert_eq!(runs.notes, [""; 0]);
    let [run] = &runs.configs[..] else {
        panic!("{:?}", runs.configs);
    };
    assert_eq!(run.values["month"].as_deref(), Some("2026-01"));
    assert_eq!(run.values["region"], None);
    assert!(run.stop_on_error);

    let shop = SHOP.parse().unwrap();
    let (keys, notice) = store.load_virtual(shop);
    assert_eq!((keys.foreign_keys.len(), notice), (1, None));
    let (diagram, notice) = store.load_diagram(shop, "shop/sales");
    assert_eq!(notice, None);
    assert_eq!((diagram.depth, diagram.positions.len()), (Some(2), 1));
}

#[test]
fn a_workspace_of_v0_10_is_read() {
    let (dir, _store) = examples();
    let open = open_workspace(&dir.path().join("workspace")).unwrap();
    assert_eq!(open.problem, None);
    let (sources, notes) = open.doc.sources();
    assert_eq!(notes, [""; 0]);
    let names: Vec<_> = sources.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Team", "Team schema"]);
    let team = TEAM.parse().unwrap();
    let [mapping] = &open.doc.mappings().into_values().collect::<Vec<_>>()[..] else {
        panic!("one mapping");
    };
    assert_eq!(mapping.source, Some(team));
    assert_eq!(mapping.schema.as_deref(), Some("sales"));
    let (keys, notice) = open.load_virtual(team);
    assert_eq!((keys.foreign_keys.len(), notice), (1, None));
    let runs = open.load_run_configs();
    assert_eq!((runs.configs.len(), runs.notes.len()), (1, 0));
}

#[test]
fn the_database_of_v0_10_is_read() {
    let (_dir, store) = examples();
    let (db, note) = store.open_db();
    assert_eq!(note, None);
    let found = store.history(db.clone(), 1000).find(&HistoryQuery {
        text: "orders".into(),
        ..HistoryQuery::default()
    });
    assert_eq!(found.len(), 1);
    assert_eq!(DraftStore::new(db.clone()).load(SHOP).unwrap().len(), 1);
    assert_eq!(
        ParamStore::new(db.clone()).recent(SHOP, 1, "month"),
        [Some("2026-01".to_string())]
    );
    assert_eq!(
        FilterHistory::new(db.clone()).recent("shop/sales.orders"),
        ["total > 10"]
    );
    let versions = RoutineVersions::new(db.clone()).list("shop/sales.total()");
    assert_eq!(versions.unwrap().len(), 1);
    let history = FileHistory::new(db);
    let [snapshot] = &history.list("file:/work/a.sql")[..] else {
        panic!("one snapshot");
    };
    assert_eq!(snapshot.reason, SnapshotReason::Manual);
    assert_eq!(snapshot.label.as_deref(), Some("Before the change"));
    assert_eq!(history.text(snapshot.id).as_deref(), Some("SELECT 1;"));
}
