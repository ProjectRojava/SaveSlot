//! Schema compare (Phase 14o): a database against a folder of DDL files and against a saved
//! snapshot. After the migration script runs, comparing again finds no differences.

use gpui_kit::{Entity, TestAppContext};
use saveslot_core::{ConnectionProfile, SqliteOpenMode, SqliteSettings};

use crate::main_window::TabView;
use crate::schema_compare_tab::SchemaCompareTab;
use crate::sidebar::SidebarEvent;
use crate::table_dialog_ui_tests::run_sql;
use crate::ui_tests::{Connected, connect_main_window, connect_profile, wait_for};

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
