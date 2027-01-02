//! Phase 12j (ADR-044): editing query results in a console. A single-table result with its key is
//! editable and applies through the same planner as a table tab; a join, an aggregate or a result
//! without the key is refused with a reason. Runs on SQLite always, on PostgreSQL and CockroachDB
//! when their test servers are set. Tables `phase12_redit*`, dropped at the end.

use gpui_kit::component::{WindowExt as _, dialog::Confirm};
use gpui_kit::{AppContext as _, Entity, TestAppContext};
use saveslot_core::CellInput;

use crate::query_tab::{EditStatus, QueryTab, RunScope};
use crate::query_ui_tests::{finished, new_query, run, set_text};
use crate::ui_tests::{Connected, connect_main_window, wait_for};

fn run_sql(cx: &mut TestAppContext, c: &Connected, q: &Entity<QueryTab>, sql: &str) {
    set_text(cx, c.window, q, sql, 0);
    run(cx, c.window, q, RunScope::All);
    finished(cx, q);
    wait_for(cx, "editability checked", |cx| {
        q.read_with(cx, |q, _| !q.edit_busy_for_test())
    });
}

fn status(cx: &mut TestAppContext, q: &Entity<QueryTab>, tab: usize) -> EditStatus {
    q.read_with(cx, |q, _| {
        q.edit_status_for_test(tab).expect("a row result")
    })
}

fn raw(
    cx: &mut TestAppContext,
    q: &Entity<QueryTab>,
    tab: usize,
    row: usize,
    col: usize,
) -> Option<String> {
    let t = q.read_with(cx, |q, _| q.result_table_for_test(tab).unwrap());
    t.read_with(cx, |t, _| t.delegate().raw(row, col).flatten())
}

/// The whole flow on one connection: refusals with reasons, then an edit and a delete applied.
fn edit_a_single_table_result(cx: &mut TestAppContext, c: &Connected, table: &str) {
    let q = new_query(cx, c.window, &c.ws, None);
    run_sql(
        cx,
        c,
        &q,
        &format!(
            "DROP TABLE IF EXISTS {table}_b;\nDROP TABLE IF EXISTS {table};\n\
             CREATE TABLE {table} (id INT PRIMARY KEY, email TEXT NOT NULL, note TEXT);\n\
             CREATE TABLE {table}_b (id INT PRIMARY KEY, a_id INT);\n\
             INSERT INTO {table} VALUES (1, 'a@x', 'n1'), (2, 'b@x', 'n2'), (3, 'c@x', NULL);\n\
             INSERT INTO {table}_b VALUES (10, 1);"
        ),
    );

    // Refusals, each with its reason.
    run_sql(
        cx,
        c,
        &q,
        &format!(
            "SELECT a.id, a.email, b.id FROM {table} a JOIN {table}_b b ON b.a_id = a.id;\n\
             SELECT count(*) FROM {table};\n\
             SELECT email FROM {table};"
        ),
    );
    let reasons: Vec<String> = (0..3)
        .map(|i| match status(cx, &q, i) {
            EditStatus::ReadOnly(r) => r,
            other => panic!("{table}: result {i} is {other:?}"),
        })
        .collect();
    assert!(reasons[0].contains("joins tables"), "{reasons:?}");
    assert!(
        reasons[1].contains("grouped") || reasons[1].contains("no column comes from a table"),
        "{reasons:?}"
    );
    assert!(reasons[2].contains("key columns (id)"), "{reasons:?}");

    // The acceptance query: editable, the expression column read-only.
    run_sql(
        cx,
        c,
        &q,
        &format!("SELECT id, email, upper(note) AS shout FROM {table} WHERE id <= 2 ORDER BY id"),
    );
    assert_eq!(status(cx, &q, 0), EditStatus::Editable, "{table}");
    let t = q.read_with(cx, |q, _| q.result_table_for_test(0).unwrap());
    t.update(cx, |t, _| {
        let d = t.delegate_mut();
        assert!(
            d.set_input(0, 2, CellInput::Value("x".into())).is_err(),
            "shout is an expression"
        );
        assert!(
            d.set_input(0, 1, CellInput::Null).is_err(),
            "email is NOT NULL"
        );
        d.set_input(0, 1, CellInput::Value("new@x".into())).unwrap();
    });
    // Delete row through the console's action, as the context menu sends it.
    cx.update_window(c.window, |_, w, cx| {
        q.update(cx, |q, cx| {
            q.select_cell_for_test(0, 1, 0);
            q.delete_result_row(w, cx);
        })
    })
    .unwrap();
    assert_eq!(q.read_with(cx, |q, cx| q.pending_result_changes(cx)), 2);
    cx.update_window(c.window, |_, w, cx| {
        q.update(cx, |q, cx| q.apply_result_for_test(0, w, cx))
    })
    .unwrap();
    wait_for(cx, "applied", |cx| {
        q.read_with(cx, |q, _| !q.edit_busy_for_test())
    });

    // The query ran again: the edit shows, the deleted row is gone, nothing is pending.
    assert_eq!(raw(cx, &q, 0, 0, 1).as_deref(), Some("new@x"), "{table}");
    let t = q.read_with(cx, |q, _| q.result_table_for_test(0).unwrap());
    assert_eq!(
        t.read_with(cx, |t, _| t.delegate().result_set().rows.len()),
        1
    );
    assert_eq!(q.read_with(cx, |q, cx| q.pending_result_changes(cx)), 0);
    assert_eq!(status(cx, &q, 0), EditStatus::Editable);

    run_sql(
        cx,
        c,
        &q,
        &format!("SELECT id, email FROM {table} ORDER BY id"),
    );
    assert_eq!(raw(cx, &q, 0, 0, 1).as_deref(), Some("new@x"));
    assert_eq!(raw(cx, &q, 0, 1, 0).as_deref(), Some("3"));

    run_sql(
        cx,
        c,
        &q,
        &format!("DROP TABLE {table}_b;\nDROP TABLE {table};"),
    );
}

#[gpui_kit::test]
fn a_single_table_result_is_edited_and_a_join_is_refused_on_both_servers(cx: &mut TestAppContext) {
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        edit_a_single_table_result(cx, &c, "phase12_redit");
    }
}

/// A connection to a new SQLite file in `dir`.
fn connect_sqlite(cx: &mut TestAppContext, dir: &tempfile::TempDir) -> Connected {
    use saveslot_core::{ConnectionProfile, SqliteOpenMode, SqliteSettings};
    let profile = ConnectionProfile::sqlite(
        "redit",
        SqliteSettings {
            path: dir.path().join("redit.sqlite"),
            open_mode: SqliteOpenMode::Create,
            journal_mode: Default::default(),
            foreign_keys: true,
        },
    );
    crate::ui_tests::connect_profile(cx, profile, None, |_| {})
}

#[gpui_kit::test]
fn a_single_table_result_is_edited_and_a_join_is_refused_on_sqlite(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let c = connect_sqlite(cx, &dir);
    edit_a_single_table_result(cx, &c, "phase12_redit");
}

/// DuckDB (always runs) does not say which table a column comes from, so its results cannot be
/// edited, and the line above them says so rather than blaming the query.
#[gpui_kit::test]
fn a_duckdb_result_says_why_it_cannot_be_edited(cx: &mut TestAppContext) {
    use saveslot_core::{ConnectionProfile, DuckDbOpenMode, DuckDbSettings};
    let dir = tempfile::tempdir().unwrap();
    let mut settings = DuckDbSettings::new(dir.path().join("phase19_redit.duckdb"));
    settings.open_mode = DuckDbOpenMode::Create;
    let profile = ConnectionProfile::duckdb("redit", settings);
    let c = crate::ui_tests::connect_profile(cx, profile, None, |_| {});
    let q = new_query(cx, c.window, &c.ws, None);
    run_sql(
        cx,
        &c,
        &q,
        "CREATE TABLE phase19_redit (id INTEGER PRIMARY KEY, v TEXT);\n\
         INSERT INTO phase19_redit VALUES (1, 'a');",
    );
    run_sql(
        cx,
        &c,
        &q,
        "SELECT id, v FROM phase19_redit;\n\
         SELECT a.id FROM phase19_redit a JOIN phase19_redit b ON a.id = b.id;",
    );
    let reason = |cx: &mut TestAppContext, tab| match status(cx, &q, tab) {
        EditStatus::ReadOnly(r) => r,
        other => panic!("result {tab} is {other:?}"),
    };
    assert_eq!(
        reason(cx, 0),
        "DuckDB does not say which table a result column comes from. Edit the rows in the table's data view."
    );
    assert!(reason(cx, 1).contains("joins tables"), "{}", reason(cx, 1));
}

#[gpui_kit::test]
fn discarding_result_edits_to_disconnect_asks_the_next_question_once(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let c = connect_sqlite(cx, &dir);
    let q = new_query(cx, c.window, &c.ws, None);
    run_sql(
        cx,
        &c,
        &q,
        "CREATE TABLE phase17_leave (id INT PRIMARY KEY, v TEXT);\n\
         INSERT INTO phase17_leave VALUES (1, 'old');",
    );
    run_sql(cx, &c, &q, "SELECT id, v FROM phase17_leave");
    let t = q.read_with(cx, |q, _| q.result_table_for_test(0).unwrap());
    t.update(cx, |t, _| {
        t.delegate_mut()
            .set_input(0, 1, CellInput::Value("new".into()))
            .unwrap()
    });
    cx.update_window(c.window, |_, w, cx| {
        c.ws.update(cx, |ws, cx| ws.disconnect(w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(q.read_with(cx, |q, cx| q.pending_result_changes(cx)), 1);
    let mut confirm = || {
        cx.dispatch_action(c.window, Confirm { secondary: false });
        cx.run_until_parked();
        (
            cx.update_window(c.window, |_, w, cx| w.has_active_dialog(cx))
                .unwrap(),
            q.read_with(cx, |q, cx| q.pending_result_changes(cx)),
        )
    };
    assert_eq!(confirm(), (true, 0), "discarded; disconnecting is asked");
    assert_eq!(confirm(), (false, 0), "and that answer disconnects");
}

#[gpui_kit::test]
fn applying_is_refused_while_the_console_has_a_transaction_open(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let table = "phase12_redit_tx";
    let q = new_query(cx, c.window, &c.ws, None);
    run_sql(
        cx,
        &c,
        &q,
        &format!(
            "DROP TABLE IF EXISTS {table};\nCREATE TABLE {table} (id INT PRIMARY KEY, v TEXT);\n\
             INSERT INTO {table} VALUES (1, 'old');"
        ),
    );
    run_sql(cx, &c, &q, &format!("BEGIN;\nSELECT id, v FROM {table}"));
    assert_eq!(status(cx, &q, 1), EditStatus::Editable);
    let t = q.read_with(cx, |q, _| q.result_table_for_test(1).unwrap());
    t.update(cx, |t, _| {
        t.delegate_mut()
            .set_input(0, 1, CellInput::Value("new".into()))
            .unwrap()
    });
    cx.update_window(c.window, |_, w, cx| {
        q.update(cx, |q, cx| q.apply_result_for_test(1, w, cx))
    })
    .unwrap();
    // Refused at once: nothing started, the edit is still pending.
    assert!(!q.read_with(cx, |q, _| q.edit_busy_for_test()));
    assert_eq!(q.read_with(cx, |q, cx| q.pending_result_changes(cx)), 1);
    // A new run keeps the result with the unapplied edit.
    run_sql(cx, &c, &q, &format!("ROLLBACK;\nSELECT v FROM {table}"));
    assert_eq!(q.read_with(cx, |q, cx| q.pending_result_changes(cx)), 1);
    let last = q.read_with(cx, |q, _| q.results.len() - 1);
    assert_eq!(raw(cx, &q, last, 0, 0).as_deref(), Some("old"));
    q.update(cx, |q, cx| q.discard_all_result_changes(cx));
    run_sql(cx, &c, &q, &format!("DROP TABLE {table}"));
}

#[gpui_kit::test]
fn the_check_after_applying_results_counts_towards_the_apply(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let table = "phase16_redit_timing";
    let q = new_query(cx, c.window, &c.ws, None);
    run_sql(
        cx,
        &c,
        &q,
        &format!(
            "DROP TABLE IF EXISTS {table};\nCREATE TABLE {table} (id INT PRIMARY KEY, v TEXT);\n\
             INSERT INTO {table} VALUES (1, 'old');"
        ),
    );
    run_sql(cx, &c, &q, &format!("SELECT id, v FROM {table}"));
    let log = cx
        .update(|cx| crate::op_log::OpLogView::global(cx))
        .expect("the operation log is installed");
    let run_steps = |cx: &mut TestAppContext| {
        log.read_with(cx, |l, _| {
            l.entries_for_test()
                .into_iter()
                .find(|e| e.action.as_deref() == Some("Run statement"))
                .map(|e| e.steps.len())
        })
    };
    let before = run_steps(cx);
    let t = q.read_with(cx, |q, _| q.result_table_for_test(0).unwrap());
    t.update(cx, |t, _| {
        t.delegate_mut()
            .set_input(0, 1, CellInput::Value("new".into()))
            .unwrap()
    });
    cx.update_window(c.window, |_, w, cx| {
        q.update(cx, |q, cx| q.apply_result_for_test(0, w, cx))
    })
    .unwrap();
    wait_for(cx, "applied and checked again", |cx| {
        q.read_with(cx, |q, cx| {
            !q.edit_busy_for_test() && q.pending_result_changes(cx) == 0
        })
    });
    wait_for(cx, "the check is logged", |cx| {
        log.read_with(cx, |l, _| {
            l.entries_for_test().iter().any(|e| {
                e.action.as_deref() == Some("Apply changes to results") && e.steps.len() > 2
            })
        })
    });
    assert_eq!(run_steps(cx), before, "the earlier run gained steps");
    run_sql(cx, &c, &q, &format!("DROP TABLE {table}"));
}
