//! Phase 13f UI tests: the "Copy to…" dialog maps the types, previews the statements and hands
//! the copy to a background task, into this connection and into another saved connection (a
//! SQLite file), with the guard rails on the target. The copy itself is tested across all engine
//! pairs in `saveslot-transfer`; these prove the wiring.

use gpui_kit::component::WindowExt as _;
use gpui_kit::{AppContext as _, Entity, TestAppContext};
use saveslot_core::{ConnectionProfile, RelationKind, RelationRef, SqliteOpenMode, SqliteSettings};
use saveslot_pg::SessionHandle;

use crate::copy_dialog::{CopyDialog, CopySource, open_copy_dialog, request_for};
use crate::data_ui_tests::run_sql;
use crate::import::{ImportStatus, ImportTasks};
use crate::state::AppState;
use crate::ui_tests::{Connected, connect_main_window, wait_for};

fn servers() -> [&'static str; 2] {
    ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"]
}

fn open(cx: &mut TestAppContext, c: &Connected, table: &str) -> Entity<CopyDialog> {
    let db = c.conns.read_with(cx, |c, _| c.profile.database.clone());
    let source = CopySource::Tables {
        schema: "public".into(),
        tables: vec![RelationRef {
            database: db.clone(),
            schema: "public".into(),
            name: table.into(),
            kind: RelationKind::Table,
        }],
    };
    let req = cx.read(|cx| request_for(&c.conns, &db, source, None, cx));
    let d = cx
        .update_window(c.window, |_, w, cx| open_copy_dialog(req, w, cx))
        .unwrap();
    wait_for(cx, "source read and target reached", |cx| {
        d.read_with(cx, |d, _| d.ready_for_test())
    });
    d
}

fn start(cx: &mut TestAppContext, c: &Connected, d: &Entity<CopyDialog>) -> ImportStatus {
    let id = cx
        .update_window(c.window, |_, _, cx| d.update(cx, |d, cx| d.start(cx)))
        .unwrap()
        .expect("the copy is set up");
    let t = cx.update(ImportTasks::global);
    wait_for(cx, "copy finished", |cx| {
        t.read_with(cx, |t, _| {
            t.get(id).is_some_and(|x| x.status != ImportStatus::Running)
        })
    });
    t.read_with(cx, |t, _| t.get(id).unwrap().status.clone())
}

/// The first cell of `sql` on a session to `profile`.
pub(crate) fn query_one(
    cx: &mut TestAppContext,
    profile: ConnectionProfile,
    password: Option<saveslot_core::Secret>,
    sql: &str,
) -> Option<String> {
    let sql = sql.to_owned();
    let rt = cx.update(|cx| cx.global::<AppState>().runtime.clone());
    let (tx, rx) = std::sync::mpsc::channel();
    let rt2 = rt.clone();
    rt.spawn(async move {
        let s = SessionHandle::connect(&rt2, &profile, password)
            .await
            .unwrap();
        let rs = s.query(&sql, 1).await.unwrap();
        let v = rs
            .rows
            .first()
            .and_then(|r| r.first())
            .and_then(|c| c.as_str().map(str::to_owned));
        s.close();
        let _ = tx.send(v);
    });
    let mut out = None;
    wait_for(cx, "query", |_| match rx.try_recv() {
        Ok(v) => {
            out = Some(v);
            true
        }
        Err(_) => false,
    });
    out.flatten()
}

fn seed(cx: &mut TestAppContext, var: &str, table: &str) {
    run_sql(cx, var, &format!("drop table if exists {table}_copy"));
    run_sql(cx, var, &format!("drop table if exists {table}"));
    run_sql(
        cx,
        var,
        &format!(
            "create table {table} (id int primary key, label varchar(20) not null, at timestamptz)"
        ),
    );
    run_sql(
        cx,
        var,
        &format!("create index {table}_label_idx on {table} (label)"),
    );
    run_sql(
        cx,
        var,
        &format!(
            "insert into {table} select g, 'row ' || g, timestamptz '2026-01-01 00:00:00+00' + g * interval '1 hour' \
             from generate_series(1, 1200) g"
        ),
    );
}

#[gpui_kit::test]
fn a_table_copies_within_the_connection_with_its_key_and_index(cx: &mut TestAppContext) {
    for var in servers() {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        let table = "phase13f_ui_orders";
        seed(cx, var, table);
        let d = open(cx, &c, table);
        let script = cx.read(|cx| d.read(cx).script_for_test(cx)).unwrap();
        for part in [
            "CREATE TABLE \"public\".\"phase13f_ui_orders_copy\"",
            "\"label\" ",
            "NOT NULL",
            "PRIMARY KEY (\"id\")",
            "CREATE INDEX \"phase13f_ui_orders_copy_label_idx\"",
        ] {
            assert!(script.contains(part), "{var}: {part} in {script}");
        }
        // An override replaces the mapped type in the statement.
        cx.update_window(c.window, |_, w, cx| {
            d.update(cx, |d, cx| d.set_override_for_test(1, "text", w, cx))
        })
        .unwrap();
        let script = cx.read(|cx| d.read(cx).script_for_test(cx)).unwrap();
        assert!(
            script.contains("\"label\" text NOT NULL"),
            "{var}: {script}"
        );
        match start(cx, &c, &d) {
            ImportStatus::Done(o) => assert_eq!(o.summary.loaded, 1200, "{var}"),
            other => panic!("{var}: {other:?}"),
        }
        let (p, pw) = crate::ui_tests::profile_from(var).unwrap();
        assert_eq!(
            query_one(
                cx,
                p.clone(),
                pw,
                &format!(
                    "select count(*) from (select * from {table} except select * from {table}_copy) x"
                )
            )
            .as_deref(),
            Some("0"),
            "{var}"
        );
        cx.update_window(c.window, |_, w, cx| w.close_all_dialogs(cx))
            .unwrap();
        run_sql(cx, var, &format!("drop table {table}_copy"));
        run_sql(cx, var, &format!("drop table {table}"));
    }
}

#[gpui_kit::test]
fn a_table_copies_to_another_saved_connection_and_read_only_targets_refuse(
    cx: &mut TestAppContext,
) {
    let var = "SAVESLOT_TEST_PG_URL";
    let Some(c) = connect_main_window(cx, var) else {
        return;
    };
    let table = "phase13f_ui_cross";
    seed(cx, var, table);
    let dir = tempfile::tempdir().unwrap();
    let mut settings = SqliteSettings::new(dir.path().join("copy.sqlite"));
    settings.open_mode = SqliteOpenMode::Create;
    let target = ConnectionProfile::sqlite("phase13f target", settings);
    let mut locked = target.clone();
    locked.id = uuid::Uuid::new_v4();
    locked.name = "phase13f locked".into();
    locked.read_only = true;
    cx.update(|cx| {
        cx.global::<AppState>()
            .store
            .save_connections(&[target.clone(), locked], &[])
            .unwrap()
    });
    let d = open(cx, &c, table);
    wait_for(cx, "saved connections listed", |cx| {
        d.read_with(cx, |d, _| d.target_names_for_test().len() == 3)
    });
    // Sorted by name: 1 is "phase13f locked", 2 "phase13f target".
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.choose_target(1, w, cx))
    })
    .unwrap();
    let refused = cx.read(|cx| d.read(cx).job(cx).err());
    assert!(
        refused.is_some_and(|e| e.contains("read-only")),
        "a read-only target refuses"
    );
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.choose_target(2, w, cx))
    })
    .unwrap();
    wait_for(cx, "target reached", |cx| {
        d.read_with(cx, |d, _| d.ready_for_test())
    });
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.set_target_for_test("main", table, w, cx))
    })
    .unwrap();
    let script = cx.read(|cx| d.read(cx).script_for_test(cx)).unwrap();
    assert!(
        script.contains("\"at\" text") && script.contains("\"id\" integer NOT NULL"),
        "SQLite types: {script}"
    );
    match start(cx, &c, &d) {
        ImportStatus::Done(o) => assert_eq!(o.summary.loaded, 1200),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        query_one(
            cx,
            target,
            None,
            &format!("select count(*) || ':' || max(label) || ':' || min(at) from {table}")
        )
        .as_deref(),
        Some("1200:row 999:2026-01-01 01:00:00+00")
    );
    cx.update_window(c.window, |_, w, cx| w.close_all_dialogs(cx))
        .unwrap();
    run_sql(cx, var, &format!("drop table {table}"));
}
