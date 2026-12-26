//! Schema compare (Phase 14o): a database against a folder of DDL files and against a saved
//! snapshot. After the migration script runs, comparing again finds no differences.

use gpui_kit::{AppContext as _, Entity, MouseButton, TestAppContext};
use saveslot_core::{
    ConnectionProfile, DdlSettings, EngineKind, Secret, SqliteOpenMode, SqliteSettings,
};

use crate::compare_ui_tests::assert_halves_line_up;
use crate::ddl_folder_ui_tests::{click, drawn, folder_profile, open_folder, write};
use crate::main_window::TabView;
use crate::schema_compare_tab::SchemaCompareTab;
use crate::sidebar::SidebarEvent;
use crate::state::AppState;
use crate::table_dialog_ui_tests::run_sql;
use crate::ui_tests::{
    Connected, connect_main_window, connect_profile, profile_from, rows, wait_for,
};

type Result_ = Result<Vec<(String, bool)>, String>;

fn open(cx: &mut TestAppContext, c: &Connected, schema: &str) -> Entity<SchemaCompareTab> {
    let database = c.conns.read_with(cx, |p, _| p.primary_database());
    let schema = schema.to_owned();
    c.sidebar.update(cx, |_, cx| {
        cx.emit(SidebarEvent::CompareSchema { database, schema });
    });
    cx.run_until_parked();
    c.ws.read_with(cx, |w, _| {
        w.tabs
            .iter()
            .rev()
            .find_map(|t| match &t.view {
                TabView::Compare(v) => Some(v.clone()),
                _ => None,
            })
            .expect("a compare tab")
    })
}

fn compare(cx: &mut TestAppContext, tab: &Entity<SchemaCompareTab>) -> Result_ {
    tab.update(cx, |t, cx| t.compare_for_test(cx));
    wait_for(cx, "the comparison", |cx| {
        tab.read_with(cx, |t, _| t.result_for_test().is_some())
    });
    tab.read_with(cx, |t, _| t.result_for_test())
        .expect("just waited for")
}

fn script(cx: &mut TestAppContext, tab: &Entity<SchemaCompareTab>) -> String {
    tab.read_with(cx, |t, _| t.script_for_test())
        .expect("a script")
}

fn run(cx: &mut TestAppContext, c: &Connected, engine: saveslot_core::EngineKind, script: &str) {
    let session = c.conns.read_with(cx, |p, _| p.session.clone());
    let dialect = saveslot_core::script::sql_dialect(engine);
    for statement in saveslot_core::sql::split_dialect(script, dialect) {
        let sql = statement.text(script);
        assert!(run_sql(cx, &session, sql), "{sql}\n{script}");
    }
}

#[gpui_kit::test]
fn a_database_is_migrated_to_match_its_ddl_files(cx: &mut TestAppContext) {
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some(c) = connect_main_window(cx, var) else {
            eprintln!("SKIP: {var} not set");
            continue;
        };
        let session = c.conns.read_with(cx, |p, _| p.session.clone());
        let engine = session.info().engine;
        let drop = "DROP SCHEMA IF EXISTS phase14_cmp CASCADE";
        assert!(run_sql(cx, &session, drop));
        for sql in [
            "CREATE SCHEMA phase14_cmp",
            "CREATE TABLE phase14_cmp.parent (id integer PRIMARY KEY, name text NOT NULL)",
            "CREATE TABLE phase14_cmp.child (id serial PRIMARY KEY, parent integer \
             REFERENCES phase14_cmp.parent (id), n integer DEFAULT 1 CHECK (n > 0))",
            "CREATE INDEX child_n ON phase14_cmp.child (n)",
            "CREATE VIEW phase14_cmp.names AS SELECT name FROM phase14_cmp.parent",
        ] {
            assert!(run_sql(cx, &session, sql), "{var}: {sql}");
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let tab = open(cx, &c, "phase14_cmp");
        // The files: the script of the database as it is now.
        let written = {
            let conns = c.conns.downgrade();
            let database = c.conns.read_with(cx, |p, _| p.primary_database());
            let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
            let out = slot.clone();
            cx.spawn(async move |mut cx| {
                let read = crate::profile_connections::ProfileConnections::read_table_schema(
                    &conns,
                    &mut cx,
                    &database,
                    "phase14_cmp",
                    &saveslot_core::timing::ActionTag::new("test"),
                )
                .await;
                *out.lock().expect("no panics hold the lock") = Some(read.map(|(_, s)| s));
            })
            .detach();
            wait_for(cx, "the schema", |_| {
                slot.lock().expect("no panics hold the lock").is_some()
            });
            let schema = slot
                .lock()
                .expect("no panics hold the lock")
                .take()
                .expect("just waited for")
                .expect("read");
            let out = saveslot_schema::generate_script(
                engine,
                "db",
                &schema,
                None,
                &saveslot_schema::GenerateOptions::default(),
            )
            .expect("a script");
            out.before
                .iter()
                .chain(&out.after)
                .map(|s| format!("{};\n", s.sql))
                .collect::<String>()
        };
        std::fs::write(dir.path().join("schema.sql"), &written).expect("written");
        tab.update(cx, |t, cx| t.set_folder_for_test(1, dir.path(), cx));
        assert_eq!(compare(cx, &tab), Ok(Vec::new()), "{var}: {written}");

        // The database drifts from the files.
        for sql in [
            "DROP VIEW phase14_cmp.names",
            "DROP INDEX phase14_cmp.child_n",
            "ALTER TABLE phase14_cmp.parent ADD COLUMN extra integer",
            "CREATE TABLE phase14_cmp.stray (id integer PRIMARY KEY)",
        ] {
            assert!(run_sql(cx, &session, sql), "{var}: {sql}");
        }
        let found = compare(cx, &tab).expect("compared");
        assert!(found.len() >= 3, "{var}: {found:?}");
        // What loses data is not ticked, and not in the script.
        assert!(
            found
                .iter()
                .any(|(what, ticked)| what.contains("stray") && !ticked),
            "{var}: {found:?}"
        );
        assert!(!script(cx, &tab).contains("stray"), "{var}");
        wait_for(cx, "the diff", |cx| {
            tab.read_with(cx, |t, _| t.has_diff_for_test())
        });
        // The other direction would make the files' side like the database.
        tab.update(cx, |t, cx| t.set_direction_for_test(false, cx));
        assert!(script(cx, &tab).contains("stray"), "{var}");
        tab.update(cx, |t, cx| {
            t.set_direction_for_test(true, cx);
            t.tick_all_for_test(cx);
        });
        let migration = script(cx, &tab);
        run(cx, &c, engine, &migration);
        assert_eq!(compare(cx, &tab), Ok(Vec::new()), "{var}: {migration}");
        assert!(run_sql(cx, &session, drop));
    }
}

#[gpui_kit::test]
fn a_snapshot_shows_what_changed_since_and_bad_folders_are_refused(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().expect("tempdir");
    let mut settings = SqliteSettings::new(dir.path().join("phase14_snap.sqlite"));
    settings.open_mode = SqliteOpenMode::Create;
    let c = connect_profile(
        cx,
        ConnectionProfile::sqlite("phase14_snap", settings),
        None,
        |_| {},
    );
    let session = c.conns.read_with(cx, |p, _| p.session.clone());
    assert!(run_sql(cx, &session, "CREATE TABLE phase14_a (n INTEGER)"));
    let database = c.conns.read_with(cx, |p, _| p.primary_database());
    let store = cx.update(|cx| {
        saveslot_store::ModelSnapshots::new(cx.global::<crate::state::AppState>().db.clone())
    });
    let before = store.list().expect("list").len();
    c.sidebar.update(cx, |_, cx| {
        cx.emit(SidebarEvent::SaveSnapshot {
            database,
            schema: "main".into(),
        });
    });
    wait_for(cx, "the snapshot", |_| {
        store.list().expect("list").len() == before + 1
    });
    assert!(run_sql(cx, &session, "CREATE TABLE phase14_b (n INTEGER)"));
    let tab = open(cx, &c, "main");
    let window = cx.windows()[0];
    window
        .update(cx, |_, window, cx| {
            tab.update(cx, |t, cx| t.set_snapshot_for_test(1, 0, window, cx));
        })
        .expect("a window");
    let found = compare(cx, &tab).expect("compared");
    assert_eq!(found, [("Drop table phase14_b".to_owned(), false)]);
    tab.update(cx, |t, cx| t.tick_all_for_test(cx));
    let migration = script(cx, &tab);
    run(cx, &c, saveslot_core::EngineKind::Sqlite, &migration);
    assert_eq!(compare(cx, &tab), Ok(Vec::new()), "{migration}");

    let empty = tempfile::tempdir().expect("tempdir");
    tab.update(cx, |t, cx| t.set_folder_for_test(1, empty.path(), cx));
    let refused = compare(cx, &tab).expect_err("no files");
    assert!(refused.contains("no .sql files"), "{refused}");
    std::fs::write(empty.path().join("other.sql"), "-- nothing here\n").expect("written");
    let refused = compare(cx, &tab).expect_err("nothing defined");
    assert!(refused.contains("define nothing"), "{refused}");
}

#[gpui_kit::test]
fn a_folder_is_applied_by_name_and_a_file_that_cannot_be_read_is_reported(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().expect("tempdir");
    let mut settings = SqliteSettings::new(dir.path().join("phase14_ddl.sqlite"));
    settings.open_mode = SqliteOpenMode::Create;
    let c = connect_profile(
        cx,
        ConnectionProfile::sqlite("phase14_ddl", settings),
        None,
        |_| {},
    );
    let session = c.conns.read_with(cx, |p, _| p.session.clone());
    assert!(run_sql(
        cx,
        &session,
        "CREATE TABLE phase14_t (n INTEGER, m INTEGER)"
    ));
    let files = tempfile::tempdir().expect("tempdir");
    let write = |name: &str, text: &[u8]| {
        std::fs::write(files.path().join(name), text).expect("written");
    };
    // The second by name alters the table of the first.
    write("b.sql", b"ALTER TABLE phase14_t ADD COLUMN m INTEGER;");
    write("a.sql", b"CREATE TABLE phase14_t (n INTEGER);");
    let tab = open(cx, &c, "main");
    tab.update(cx, |t, cx| t.set_folder_for_test(1, files.path(), cx));
    assert_eq!(compare(cx, &tab), Ok(Vec::new()));
    let reports = |cx: &mut TestAppContext| tab.read_with(cx, |t, _| t.reports_for_test());
    assert_eq!(reports(cx), Vec::<String>::new());

    write("c.sql", &[0xff, 0xfe]);
    assert_eq!(compare(cx, &tab), Ok(Vec::new()));
    assert_eq!(reports(cx), ["c.sql: it is not UTF-8 text"]);

    // With nothing left to compare, the reasons are what there is to say.
    write("e.sql", &[0xff]);
    std::fs::remove_file(files.path().join("a.sql")).expect("removed");
    std::fs::remove_file(files.path().join("b.sql")).expect("removed");
    let refused = compare(cx, &tab).expect_err("nothing read");
    assert_eq!(
        refused,
        "Cannot read c.sql: it is not UTF-8 text. Cannot read e.sql: it is not UTF-8 text."
    );
    write("d.sql", b"-- nothing here\n");
    let refused = compare(cx, &tab).expect_err("nothing defined");
    assert!(refused.contains("define nothing"), "{refused}");
    assert!(refused.contains("c.sql: it is not UTF-8 text"), "{refused}");
}

#[test]
fn a_file_of_a_windows_editor_is_read_from_its_first_line() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join("a.sql"),
        "\u{feff}CREATE TABLE t (id int);\r\nCREATE TABLE u (id int);",
    )
    .expect("written");
    let folder =
        saveslot_store::read_ddl_folder(dir.path(), &[], &Default::default()).expect("a folder");
    let files: Vec<saveslot_schema::DdlFile> = folder
        .files
        .into_iter()
        .map(|f| saveslot_schema::DdlFile {
            name: f.name,
            text: f.text,
        })
        .collect();
    let read = saveslot_schema::read_ddl(saveslot_core::EngineKind::Postgres, "db", None, &files);
    assert_eq!(read.reports, []);
    let line = |name: &str| {
        let object = read
            .model
            .schemas
            .iter()
            .flat_map(|s| &s.objects)
            .find(|o| o.meta.name == name)
            .expect("the table");
        read.places
            .get(&object.meta.id, None)
            .expect("a place")
            .line
    };
    assert_eq!((line("t"), line("u")), (1, 2));
}

const PHASE17: &str = "phase17_ddl";

/// Saves `profiles` as the connections of this computer.
fn save(cx: &mut TestAppContext, profiles: &[ConnectionProfile]) {
    cx.read(|cx| {
        cx.global::<AppState>()
            .store
            .save_connections(profiles, &[])
    })
    .expect("saved");
}

fn sqlite(dir: &std::path::Path) -> ConnectionProfile {
    let mut settings = SqliteSettings::new(dir.join("phase17.sqlite"));
    settings.open_mode = SqliteOpenMode::Create;
    ConnectionProfile::sqlite("phase17", settings)
}

/// The migration buttons that are offered.
fn offered(cx: &mut TestAppContext, c: &Connected) -> Vec<&'static str> {
    let all = ["migration-copy", "migration-console", "migration-save"];
    drawn(cx, c.window, &all)
}

/// What the test does on one engine: `(schema, statements before, statements after)`.
fn phase17_schema(engine: EngineKind) -> (&'static str, Vec<String>, Vec<String>) {
    match engine {
        EngineKind::Sqlite => ("main", Vec::new(), Vec::new()),
        EngineKind::MySql | EngineKind::MariaDb => {
            let drop = format!("DROP DATABASE IF EXISTS {PHASE17}");
            let create = format!("CREATE DATABASE {PHASE17}");
            (PHASE17, vec![drop.clone(), create], vec![drop])
        }
        EngineKind::Postgres | EngineKind::Cockroach => {
            let drop = format!("DROP SCHEMA IF EXISTS {PHASE17} CASCADE");
            let create = format!("CREATE SCHEMA {PHASE17}");
            (PHASE17, vec![drop.clone(), create], vec![drop])
        }
    }
}

/// The files of the folder, in the engine's own words: names without a schema, a child that is
/// read before its parent, and an index in a folder whose name comes first.
fn phase17_files(engine: EngineKind) -> [(&'static str, &'static str); 3] {
    let index = (
        "indexes/child_n.sql",
        "CREATE INDEX child_n ON child (n);\n",
    );
    match engine {
        EngineKind::MySql | EngineKind::MariaDb => [
            (
                "tables/child.sql",
                "CREATE TABLE child (\n  id INT NOT NULL AUTO_INCREMENT,\n  parent INT NOT NULL,\n  \
                 n INT DEFAULT 1,\n  PRIMARY KEY (id),\n  CONSTRAINT child_parent FOREIGN KEY \
                 (parent) REFERENCES parent (id)\n) ENGINE=InnoDB;\n",
            ),
            (
                "tables/parent.sql",
                "CREATE TABLE parent (id INT NOT NULL PRIMARY KEY, name VARCHAR(80) NOT NULL);\n",
            ),
            index,
        ],
        _ => [
            (
                "tables/child.sql",
                "CREATE TABLE child (id integer PRIMARY KEY, parent integer NOT NULL REFERENCES \
                 parent (id), n integer DEFAULT 1);\n",
            ),
            (
                "tables/parent.sql",
                "CREATE TABLE parent (id integer PRIMARY KEY, name text NOT NULL);\n",
            ),
            index,
        ],
    }
}

#[gpui_kit::test]
fn a_saved_ddl_folder_migrates_a_database_and_then_they_are_equal(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let vars = [
        ("SAVESLOT_TEST_PG_URL", EngineKind::Postgres),
        ("SAVESLOT_TEST_CRDB_URL", EngineKind::Cockroach),
        ("SAVESLOT_TEST_MYSQL_URL", EngineKind::MySql),
        ("SAVESLOT_TEST_MARIADB_URL", EngineKind::MariaDb),
    ];
    let file = tempfile::tempdir().expect("tempdir");
    let mut servers = vec![(sqlite(file.path()), None)];
    let mut wanted = vec![EngineKind::Sqlite];
    for (var, engine) in vars {
        if std::env::var_os(var).is_none() {
            eprintln!("SKIP: {var} not set");
            continue;
        }
        wanted.push(engine);
        let (mut profile, mut password) = profile_from(var).expect("a URL");
        if matches!(profile.engine, EngineKind::MySql | EngineKind::MariaDb) {
            // The user of the URL may not create a database (`dev/mysql/README.md`).
            profile.user = "root".into();
            password = Some(Secret::new("root"));
        }
        servers.push((profile, password));
    }
    let mut ran = Vec::new();
    for (profile, password) in servers {
        let c = connect_profile(cx, profile, password, |_| {});
        let session = c.conns.read_with(cx, |p, _| p.session.clone());
        let engine = session.info().engine;
        let (schema, before, after) = phase17_schema(engine);
        let files = phase17_files(engine);
        let dir = tempfile::tempdir().expect("tempdir");
        for (name, text) in files {
            write(dir.path(), name, text);
        }
        // The database: without the index, and with a column no file has.
        let [(_, child), (_, parent), _] = files;
        let qualified = |sql: &str| {
            sql.replace("TABLE ", &format!("TABLE {schema}."))
                .replace("REFERENCES ", &format!("REFERENCES {schema}."))
        };
        let own = |sql: &str| match engine {
            EngineKind::Sqlite => sql.to_owned(),
            _ => qualified(sql),
        };
        let extra = format!("ALTER TABLE {schema}.parent ADD COLUMN extra integer");
        for sql in before
            .into_iter()
            .chain([own(parent), own(child), extra.clone()])
        {
            assert!(run_sql(cx, &session, &sql), "{engine:?}: {sql}");
        }
        let folder = ConnectionProfile::ddl_folder(
            "Shop files",
            engine,
            DdlSettings {
                path: dir.path().to_owned(),
                schema: (engine != EngineKind::Sqlite).then(|| schema.to_owned()),
                read_first: vec!["tables/".into()],
            },
        );
        save(cx, std::slice::from_ref(&folder));

        let tab = open(cx, &c, schema);
        tab.update(cx, |t, cx| t.set_source_for_test(1, &folder, cx));
        let found = compare(cx, &tab).expect("compared");
        assert_eq!(found.len(), 2, "{engine:?}: {found:?}");
        assert_eq!(offered(cx, &c).len(), 3, "{engine:?}");
        tab.update(cx, |t, cx| t.tick_all_for_test(cx));
        let migration = script(cx, &tab);
        assert!(
            migration.contains("child_n") && migration.contains("extra"),
            "{engine:?}: {migration}"
        );
        run(cx, &c, engine, &migration);
        assert_eq!(compare(cx, &tab), Ok(Vec::new()), "{engine:?}: {migration}");

        // The other way round it is the files that would change, which nothing here can do.
        assert!(run_sql(cx, &session, &extra), "{engine:?}");
        assert_eq!(compare(cx, &tab).map(|f| f.len()), Ok(1), "{engine:?}");
        tab.update(cx, |t, cx| t.set_direction_for_test(false, cx));
        let to_files = script(cx, &tab);
        assert!(
            to_files.contains("Changes: DDL source Shop files") && to_files.contains("extra"),
            "{engine:?}: {to_files}"
        );
        assert_eq!(offered(cx, &c), ["migration-copy", "migration-save"]);
        for sql in after {
            assert!(run_sql(cx, &session, &sql), "{engine:?}: {sql}");
        }
        ran.push(engine);
    }
    // What each server says it is, so a variable with the address of another one is found out.
    assert_eq!(ran, wanted);
}

#[gpui_kit::test]
fn the_choice_lists_saved_folders_of_this_computer_and_of_the_workspace(cx: &mut TestAppContext) {
    let (dir, root) = (
        tempfile::tempdir().expect("tempdir"),
        tempfile::tempdir().expect("tempdir"),
    );
    let c = connect_profile(cx, sqlite(dir.path()), None, |_| {});
    let sources = |cx: &mut TestAppContext, tab: &Entity<SchemaCompareTab>| {
        tab.read_with(cx, |t, _| t.sources_for_test())
    };
    let tab = open(cx, &c, "main");
    assert_eq!(sources(cx, &tab), Vec::<String>::new());
    // Nothing to choose from: it says so.
    click(cx, c.window, "side-1-Source", gpui_kit::MouseButton::Left);
    assert_eq!(drawn(cx, c.window, &["no-sources"]), ["no-sources"]);

    let named = |name: &str, path: &str| {
        let mut p = folder_profile(std::path::Path::new(path), EngineKind::Postgres);
        p.name = name.into();
        p
    };
    save(
        cx,
        &[
            ConnectionProfile::new("A server"),
            named("shop", "/srv/shop"),
            named("Cellar", "/srv/cellar"),
        ],
    );
    write(root.path(), "db/t.sql", "CREATE TABLE t (id int);");
    let id = "6f2c1a10-0000-4000-8000-000000000017"
        .parse()
        .expect("an id");
    let mut doc = saveslot_core::workspace::WorkspaceDoc::new(id);
    doc.set_source(&named("My team's", "db"));
    doc.set_source(&ConnectionProfile::new("Another server"));
    write(root.path(), ".saveslot/workspace.toml", doc.to_text());
    cx.update_window(c.window, |_, w, cx| {
        c.view
            .update(cx, |v, cx| v.open_folder(root.path().to_path_buf(), w, cx))
    })
    .expect("a window");
    cx.run_until_parked();
    let team = cx.read(|cx| {
        let w = crate::workspace_state::current(cx).expect("a workspace");
        w.read(cx).open.root.join("db").display().to_string()
    });
    // One that was added since the tab was opened is there when the choice is made.
    click(cx, c.window, "side-1-Source", gpui_kit::MouseButton::Left);
    assert_eq!(
        sources(cx, &tab),
        [
            "Cellar · /srv/cellar".to_owned(),
            format!("My team's · {team}"),
            "shop · /srv/shop".to_owned(),
        ]
    );
    assert!(drawn(cx, c.window, &["no-sources"]).is_empty());
    let why = compare(cx, &tab).expect_err("nothing chosen");
    assert_eq!(why, "Choose a DDL source for the right side.");
}

#[gpui_kit::test]
fn a_saved_folder_keeps_its_own_dialect(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    write(dir.path(), "t.sql", "CREATE TABLE t (id int);");
    let (c, _files) = open_folder(
        cx,
        &[("t.sql", "CREATE TABLE t (id int);")],
        EngineKind::Postgres,
    );
    let folder = folder_profile(dir.path(), EngineKind::Sqlite);
    save(cx, std::slice::from_ref(&folder));
    let tab = open(cx, &c, "public");
    tab.update(cx, |t, cx| t.set_source_for_test(1, &folder, cx));
    assert_eq!(
        compare(cx, &tab),
        Err("a PostgreSQL schema cannot be compared with a SQLite schema".to_owned())
    );
}

/// A SQLite database with the table `t`, and a saved folder to compare it with.
fn against_folder(
    cx: &mut TestAppContext,
    dir: &std::path::Path,
) -> (Connected, ConnectionProfile, Entity<SchemaCompareTab>) {
    cx.executor().allow_parking();
    let c = connect_profile(cx, sqlite(dir), None, |_| {});
    let session = c.conns.read_with(cx, |p, _| p.session.clone());
    assert!(run_sql(cx, &session, "CREATE TABLE t (id INTEGER)"));
    let folder = folder_profile(&dir.join("files"), EngineKind::Sqlite);
    write(dir, "files/t.sql", "CREATE TABLE t (id INTEGER);\n");
    save(cx, std::slice::from_ref(&folder));
    let tab = open(cx, &c, "main");
    tab.update(cx, |t, cx| t.set_source_for_test(1, &folder, cx));
    (c, folder, tab)
}

#[gpui_kit::test]
fn what_a_saved_folder_could_not_read_is_listed_above_the_result(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (c, folder, tab) = against_folder(cx, dir.path());
    assert_eq!(compare(cx, &tab), Ok(Vec::new()));
    assert!(drawn(cx, c.window, &["compare-reports"]).is_empty());

    write(dir.path(), "files/bad.sql", b"\xff\xfe");
    write(
        dir.path(),
        "files/t.sql",
        "CREATE TABLE t (id INTEGER);\nCREATE TABEL u (id INTEGER);\nINSERT INTO t VALUES (1);\n",
    );
    // Whichever side it is.
    for side in [1, 0] {
        tab.update(cx, |t, cx| {
            t.set_database_for_test(1 - side, cx);
            t.set_source_for_test(side, &folder, cx);
        });
        assert_eq!(compare(cx, &tab), Ok(Vec::new()));
        let unread = tab.read_with(cx, |t, _| t.reports_for_test());
        assert_eq!(unread.len(), 2, "{unread:?}");
        assert_eq!(unread[0], "bad.sql: it is not UTF-8 text");
        assert!(
            unread[1].starts_with("t.sql:2: ") && unread[1].contains("TABEL"),
            "{unread:?}"
        );
        assert_eq!(
            drawn(cx, c.window, &["compare-reports"]),
            ["compare-reports"]
        );
    }
}

#[gpui_kit::test]
fn a_saved_folder_that_cannot_be_read_says_why(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (_c, _folder, tab) = against_folder(cx, dir.path());
    let files = dir.path().join("files");
    let big = files.join("big.sql");
    std::fs::File::create(&big)
        .and_then(|f| f.set_len(33 * 1024 * 1024))
        .expect("a large file");
    let why = compare(cx, &tab).expect_err("too large");
    assert!(why.contains("larger than 32 MB"), "{why}");
    std::fs::remove_file(big).expect("removed");

    write(&files, "t.sql", "-- nothing here\n");
    let why = compare(cx, &tab).expect_err("nothing defined");
    assert!(why.contains("define nothing in the schema main"), "{why}");
    assert!(!why.contains("Not read"), "{why}");

    // What could not be read may be the reason: the first is named, the others counted.
    write(
        &files,
        "t.sql",
        "-- a typing error\nCREATE TABEL t (id INTEGER);\nCREATE TABEL u (id INTEGER);\n",
    );
    let why = compare(cx, &tab).expect_err("nothing defined");
    assert!(why.contains("Not read: t.sql:2: "), "{why}");
    assert!(why.contains("TABEL t") && !why.contains("TABEL u"), "{why}");
    assert!(why.ends_with("and 1 more."), "{why}");

    std::fs::remove_dir_all(&files).expect("removed");
    let why = compare(cx, &tab).expect_err("gone");
    assert_eq!(why, format!("{} does not exist.", files.display()));
}

#[gpui_kit::test]
fn a_loose_folder_is_read_in_the_dialect_of_the_saved_one(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (c, _, tab) = against_folder(cx, dir.path());
    let (saved, loose) = (dir.path().join("saved"), dir.path().join("loose"));
    let two = "CREATE TABLE t (id int);\nCREATE SCHEMA b;\nCREATE TABLE b.u (id serial);\n";
    write(&saved, "t.sql", two);
    write(
        &loose,
        "t.sql",
        two.replace("(id serial)", "(id serial, n int)"),
    );
    let mut folder = folder_profile(&saved, EngineKind::Postgres);
    folder.ddl.as_mut().expect("a folder").schema = Some("app".into());
    save(cx, std::slice::from_ref(&folder));
    click(cx, c.window, "side-1-Source", gpui_kit::MouseButton::Left);
    // Names without a schema go to the saved folder's own, which is the one compared.
    for side in [0, 1] {
        tab.update(cx, |t, cx| {
            t.set_source_for_test(side, &folder, cx);
            t.set_folder_for_test(1 - side, &loose, cx);
        });
        assert_eq!(compare(cx, &tab), Ok(Vec::new()));
    }
    write(&loose, "t.sql", "CREATE TABLE t (id int, n int);");
    let found = compare(cx, &tab).expect("compared");
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].0.contains("table t"), "{found:?}");
}

#[gpui_kit::test]
fn two_saved_folders_are_compared_in_the_schema_of_the_left_one(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (c, _, tab) = against_folder(cx, dir.path());
    let folder = |name: &str, schema: &str, text: &str| {
        write(dir.path(), &format!("{name}/t.sql"), text);
        let mut p = folder_profile(&dir.path().join(name), EngineKind::Postgres);
        p.name = name.into();
        p.ddl.as_mut().expect("a folder").schema = Some(schema.into());
        p
    };
    let table = "CREATE TABLE app.t (id int);\n";
    let public = folder("in_public", "public", table);
    let app = folder("in_app", "app", table);
    let more = folder(
        "more",
        "app",
        "CREATE TABLE t (id int, n int);\nCREATE TABLE other.u (id int);\n\
         CREATE VIEW other.v AS SELECT id FROM other.u;\n",
    );
    save(cx, &[public.clone(), app.clone(), more.clone()]);
    click(cx, c.window, "side-1-Source", gpui_kit::MouseButton::Left);
    let both = |cx: &mut TestAppContext, left, right| {
        tab.update(cx, |t, cx| {
            t.set_source_for_test(0, left, cx);
            t.set_source_for_test(1, right, cx);
        });
        compare(cx, &tab)
    };
    // The default schema of the other is empty, and no difference.
    assert_eq!(both(cx, &app, &public), Ok(Vec::new()));
    let why = both(cx, &public, &app).expect_err("nothing in public");
    assert!(
        why.contains("in_public define nothing in the schema public"),
        "{why}"
    );
    // What only one side has in another schema is neither dropped nor created.
    for (left, right) in [(&app, &more), (&more, &app)] {
        let found = both(cx, left, right).expect("compared");
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].0.contains("table t"), "{found:?}");
    }
}

#[gpui_kit::test]
fn two_loose_folders_are_compared_even_when_the_left_defines_nothing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (_c, _, tab) = against_folder(cx, dir.path());
    write(dir.path(), "a/t.sql", "-- nothing here\n");
    write(dir.path(), "b/t.sql", "CREATE TABLE t (id INTEGER);\n");
    tab.update(cx, |t, cx| {
        t.set_folder_for_test(0, &dir.path().join("a"), cx);
        t.set_folder_for_test(1, &dir.path().join("b"), cx);
    });
    assert_eq!(
        compare(cx, &tab),
        Ok(vec![("Create table t".to_owned(), true)])
    );
}

#[gpui_kit::test]
fn a_direction_chosen_while_a_comparison_runs_is_the_one_of_the_script(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (_c, _, tab) = against_folder(cx, dir.path());
    write(
        dir.path(),
        "files/t.sql",
        "CREATE TABLE t (id INTEGER);\nCREATE TABLE u (id INTEGER);\n",
    );
    // The files have one table more: the database gets it, or the files lose it.
    for (forward, change) in [(false, "Drop table u"), (true, "Create table u")] {
        tab.update(cx, |t, cx| {
            t.compare_for_test(cx);
            t.set_direction_for_test(forward, cx);
        });
        wait_for(cx, "the comparison", |cx| {
            tab.read_with(cx, |t, _| t.result_for_test().is_some())
        });
        let found = tab
            .read_with(cx, |t, _| t.result_for_test())
            .expect("just waited for")
            .expect("compared");
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].0, change);
        tab.update(cx, |t, cx| t.tick_all_for_test(cx));
        let changed = if forward { "phase17: " } else { "DDL source" };
        let script = script(cx, &tab);
        assert!(script.contains(&format!("Changes: {changed}")), "{script}");
    }
}

#[gpui_kit::test]
fn reading_stops_when_another_comparison_starts_or_the_tab_closes(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().expect("tempdir");
    let (c, _, tab) = against_folder(cx, dir.path());
    let start = |cx: &mut TestAppContext| {
        tab.update(cx, |t, cx| {
            t.compare_for_test(cx);
            t.stopped_for_test().expect("a comparison")
        })
    };
    let first = start(cx);
    assert!(!first.load(Ordering::Relaxed));
    let second = start(cx);
    assert!(first.load(Ordering::Relaxed) && !second.load(Ordering::Relaxed));
    drop(tab);
    c.ws.update(cx, |ws, cx| ws.close_tab(0, cx));
    cx.run_until_parked();
    assert!(second.load(Ordering::Relaxed));
}

#[gpui_kit::test]
fn the_right_side_of_a_diff_starts_at_the_same_place_on_every_line(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().expect("tempdir");
    let mut settings = SqliteSettings::new(dir.path().join("phase17_lines.sqlite"));
    settings.open_mode = SqliteOpenMode::Create;
    let c = connect_profile(
        cx,
        ConnectionProfile::sqlite("phase17_lines", settings),
        None,
        |_| {},
    );
    let session = c.conns.read_with(cx, |p, _| p.session.clone());
    let table = "CREATE TABLE phase17_t (n INTEGER, a_much_longer_name TEXT";
    assert!(run_sql(cx, &session, &format!("{table})")));
    let files = tempfile::tempdir().expect("tempdir");
    std::fs::write(files.path().join("t.sql"), format!("{table}, m TEXT);")).expect("written");
    let tab = open(cx, &c, "main");
    tab.update(cx, |t, cx| t.set_folder_for_test(1, files.path(), cx));
    assert_eq!(compare(cx, &tab).expect("compared").len(), 1);

    assert_halves_line_up(cx, c.window, 3);
}

#[gpui_kit::test]
fn compare_schema_chosen_with_enter_in_find_action_opens_the_comparison(cx: &mut TestAppContext) {
    let (c, _dir) = open_folder(
        cx,
        &[("t.sql", "CREATE TABLE t (id integer);")],
        EngineKind::Postgres,
    );
    cx.update(crate::keymap::bind_keys);
    let row = rows(cx, &c)
        .into_iter()
        .find(|r| r.label == "public")
        .expect("the schema's row");
    let marker: &'static str = format!("row-{}", row.id).leak();
    click(cx, c.window, marker, MouseButton::Left);
    cx.simulate_keystrokes(c.window, "secondary-shift-a");
    cx.simulate_input(c.window, "compare schema");
    cx.simulate_keystrokes(c.window, "enter");
    cx.run_until_parked();
    c.ws.read_with(cx, |w, _| {
        assert!(
            matches!(w.tabs.first().map(|t| &t.view), Some(TabView::Compare(_))),
            "no comparison"
        )
    });
}
