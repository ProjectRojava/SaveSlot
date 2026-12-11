//! Phase 13j UI tests: "Generate test data…" previews the rows it will write and runs in the
//! background, filling the referenced table first, on PostgreSQL, CockroachDB and SQLite; it
//! refuses read-only connections and asks before writing to production. Generation itself is
//! tested in `saveslot-core::test_data` and `saveslot-transfer/tests/test_data.rs`.

use gpui_kit::{AppContext as _, Entity, TestAppContext};
use saveslot_core::tasks::TaskState;
use saveslot_core::test_data::GenKind;
use saveslot_core::{
    ConnectionProfile, EnvTag, RelationKind, RelationRef, SqliteOpenMode, SqliteSettings,
};

use crate::copy_ui_tests::query_one;
use crate::task_manager::TaskManager;
use crate::test_data_dialog::{TestDataDialog, open_test_data_dialog, request_for};
use crate::ui_tests::{Connected, connect_profile, profile_from, wait_for};

fn open(
    cx: &mut TestAppContext,
    c: &Connected,
    schema: &str,
    table: &str,
) -> Entity<TestDataDialog> {
    let db = c.conns.read_with(cx, |c, _| c.profile.database.clone());
    let target = RelationRef {
        database: db,
        schema: schema.to_owned(),
        name: table.to_owned(),
        kind: RelationKind::Table,
    };
    let req = cx.read(|cx| request_for(&c.conns, target, cx));
    let d = cx
        .update_window(c.window, |_, w, cx| open_test_data_dialog(req, w, cx))
        .unwrap();
    wait_for(cx, "table read", |cx| {
        d.read_with(cx, |d, _| d.loaded_for_test())
    });
    d
}

fn sqlite(dir: &std::path::Path) -> ConnectionProfile {
    let mut s = SqliteSettings::new(dir.join("testdata.sqlite"));
    s.open_mode = SqliteOpenMode::Create;
    ConnectionProfile::sqlite("phase13j lite", s)
}

#[gpui_kit::test]
fn test_data_previews_and_fills_a_table_and_its_parent_on_every_engine(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut targets: Vec<(ConnectionProfile, Option<saveslot_core::Secret>, &str)> =
        ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"]
            .into_iter()
            .filter_map(profile_from)
            .map(|(p, pw)| (p, pw, "public"))
            .collect();
    targets.push((sqlite(dir.path()), None, "main"));
    for (profile, pw, schema) in targets {
        let name = profile.name.clone();
        let c = connect_profile(cx, profile.clone(), pw.clone(), |_| {});
        for sql in [
            "DROP TABLE IF EXISTS phase13j_ui_child",
            "DROP TABLE IF EXISTS phase13j_ui_parent",
            "CREATE TABLE phase13j_ui_parent (id INTEGER PRIMARY KEY, name TEXT NOT NULL)",
            "CREATE TABLE phase13j_ui_child (id INTEGER PRIMARY KEY, \
             parent_id INTEGER NOT NULL REFERENCES phase13j_ui_parent (id), status TEXT NOT NULL)",
        ] {
            query_one(cx, profile.clone(), pw.clone(), sql);
        }
        let d = open(cx, &c, schema, "phase13j_ui_child");
        cx.update_window(c.window, |_, w, cx| {
            d.update(cx, |d, cx| {
                d.set_generator_for_test("status", GenKind::List, "open, closed", w, cx);
                d.set_rows_for_test("50", Some("10"), w, cx);
                d.refresh_preview(cx);
            })
        })
        .unwrap();
        wait_for(cx, "preview", |cx| {
            d.read_with(cx, |d, _| {
                d.preview_for_test().is_some() || d.error_for_test().is_some()
            })
        });
        let (cols, rows) = d
            .read_with(cx, |d, _| d.preview_for_test().cloned())
            .unwrap_or_else(|| {
                panic!(
                    "{name}: {:?}",
                    d.read_with(cx, |d, _| d.error_for_test().map(str::to_owned))
                )
            });
        assert_eq!(rows.len(), 20, "{name}");
        let status = cols.iter().position(|c| c == "status").unwrap();
        assert!(
            rows.iter()
                .all(|r| matches!(r[status].as_str(), Some("open" | "closed"))),
            "{name}"
        );
        let id = cx
            .update_window(c.window, |_, _, cx| d.update(cx, |d, cx| d.start(cx)))
            .unwrap()
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let m = cx.update(TaskManager::global);
        wait_for(cx, "generated", |cx| {
            m.read_with(cx, |m, _| {
                m.tasks().iter().any(|t| t.id == id && !t.state.is_active())
            })
        });
        let (state, done, total) = m.read_with(cx, |m, _| {
            let t = m.tasks().iter().find(|t| t.id == id).unwrap();
            (t.state.clone(), t.progress.done, t.progress.total)
        });
        assert_eq!(state, TaskState::Done, "{name}");
        assert_eq!((done, total), (60, Some(60)), "{name}");
        let count =
            |cx: &mut TestAppContext, sql: &str| query_one(cx, profile.clone(), pw.clone(), sql);
        assert_eq!(
            count(cx, "SELECT count(*) FROM phase13j_ui_parent").as_deref(),
            Some("10"),
            "{name}"
        );
        assert_eq!(
            count(cx, "SELECT count(*) FROM phase13j_ui_child").as_deref(),
            Some("50"),
            "{name}"
        );
        assert_eq!(
            count(
                cx,
                "SELECT count(*) FROM phase13j_ui_child WHERE status NOT IN ('open', 'closed')"
            )
            .as_deref(),
            Some("0"),
            "{name}"
        );
        query_one(
            cx,
            profile.clone(),
            pw.clone(),
            "DROP TABLE phase13j_ui_child",
        );
        query_one(cx, profile, pw, "DROP TABLE phase13j_ui_parent");
    }
}

#[gpui_kit::test]
fn read_only_and_production_connections_are_guarded(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("guard.sqlite");
    {
        let mut s = SqliteSettings::new(path.clone());
        s.open_mode = SqliteOpenMode::Create;
        let p = ConnectionProfile::sqlite("phase13j setup", s);
        // Connecting sets up the app state the setup query needs.
        connect_profile(cx, p.clone(), None, |_| {});
        query_one(
            cx,
            p,
            None,
            "CREATE TABLE phase13j_guard (id INTEGER PRIMARY KEY, name TEXT)",
        );
    }
    let mut s = SqliteSettings::new(path);
    s.open_mode = SqliteOpenMode::ReadWrite;
    let mut prod = ConnectionProfile::sqlite("phase13j prod", s);
    prod.color = EnvTag::Prod;
    let mut ro = prod.clone();
    ro.read_only = true;
    for (p, expected) in [(ro, "read-only"), (prod, "production")] {
        let c = connect_profile(cx, p, None, |_| {});
        let d = open(cx, &c, "main", "phase13j_guard");
        let err = cx.read(|cx| d.read(cx).job(cx).err()).unwrap_or_default();
        assert!(err.contains(expected), "{err}");
    }
}
