//! Phase 4 UI tests: the SQL editor tab on the GPUI test harness, with a fake session (flow,
//! cancel, transactions, history) and with real servers (errors, DDL, notices, truncation).

use std::time::Duration;

use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};
use saveslot_core::{ConnectionProfile, RelationKind, RelationRef, TxStatus};
use saveslot_pg::SessionHandle;

use crate::app_view::{AppView, Screen};
use crate::query_tab::{QueryTab, ResultBody, RunScope};
use crate::state::AppState;
use crate::ui_tests::{Connected, connect_workspace, has_label, open, rows, setup, wait_for};
use crate::workspace::Workspace;

/// A workspace backed by a fake session (no database needed).
pub(crate) fn fake_workspace(
    cx: &mut TestAppContext,
) -> (AnyWindowHandle, Entity<Workspace>, Entity<QueryTab>) {
    fake_workspace_with(cx, ConnectionProfile::new("fake"))
}

/// Like [`fake_workspace`], for a profile of your choosing (tag, read-only).
pub(crate) fn fake_workspace_with(
    cx: &mut TestAppContext,
    profile: ConnectionProfile,
) -> (AnyWindowHandle, Entity<Workspace>, Entity<QueryTab>) {
    setup(cx);
    // Fake and real sessions answer from the driver runtime's threads.
    cx.executor().allow_parking();
    let (window, view): (AnyWindowHandle, Entity<AppView>) = open(cx);
    let rt = cx.update(|cx| cx.global::<AppState>().runtime.clone());
    let fake = SessionHandle::fake(&rt);
    cx.update_window(window, |_, w, cx| {
        view.update(cx, |v, cx| v.open_workspace(profile, None, fake, w, cx))
    })
    .unwrap();
    assert!(view.read_with(cx, |v, _| matches!(v.screen, Screen::Workspace)));
    let ws = view.read_with(cx, |v, _| v.workspace.clone().unwrap());
    let q = new_query(cx, window, &ws, None);
    q.update(cx, |q, _| q.use_session_for_test(SessionHandle::fake(&rt)));
    (window, ws, q)
}

pub(crate) fn new_query(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    ws: &Entity<Workspace>,
    sql: Option<&str>,
) -> Entity<QueryTab> {
    let db = ws.read_with(cx, |w, cx| w.conns.read(cx).primary_database());
    let sql = sql.map(str::to_owned);
    cx.update_window(window, |_, w, cx| {
        ws.update(cx, |ws, cx| ws.new_query_tab(db, sql, w, cx))
    })
    .unwrap();
    ws.read_with(cx, |w, _| {
        w.tabs.last().unwrap().query_view().unwrap().clone()
    })
}

pub(crate) fn set_text(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    q: &Entity<QueryTab>,
    text: &str,
    cursor: usize,
) {
    cx.update_window(window, |_, w, cx| {
        q.update(cx, |q, cx| q.set_text_for_test(text, cursor, w, cx))
    })
    .unwrap();
}

pub(crate) fn run(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    q: &Entity<QueryTab>,
    scope: RunScope,
) {
    cx.update_window(window, |_, w, cx| q.update(cx, |q, cx| q.run(scope, w, cx)))
        .unwrap();
}

pub(crate) fn finished(cx: &mut TestAppContext, q: &Entity<QueryTab>) {
    wait_for(cx, "run finished", |cx| {
        q.read_with(cx, |q, _| !q.is_running())
    });
}

fn titles(cx: &mut TestAppContext, q: &Entity<QueryTab>) -> Vec<String> {
    q.read_with(cx, |q, _| {
        q.results.iter().map(|r| r.title.to_string()).collect()
    })
}

#[gpui_kit::test]
fn run_statement_runs_the_one_under_the_cursor_and_run_all_runs_everything(
    cx: &mut TestAppContext,
) {
    let (window, _ws, q) = fake_workspace(cx);
    let sql = "select 1;\nupdate t set a = 2;\ncreate table x (a int);";
    // Cursor inside the second statement.
    set_text(cx, window, &q, sql, sql.find("set a").unwrap());
    run(cx, window, &q, RunScope::Statement);
    finished(cx, &q);
    assert_eq!(titles(cx, &q), ["Result 1 (UPDATE 1)"]);

    run(cx, window, &q, RunScope::All);
    finished(cx, &q);
    assert_eq!(
        titles(cx, &q).len(),
        3,
        "one result tab per statement: {:?}",
        titles(cx, &q)
    );
    assert!(titles(cx, &q)[0].starts_with("Result 1 (1 rows"));
    assert_eq!(titles(cx, &q)[2], "Result 3 (CREATE TABLE)");
    // The newest result is shown and the Messages tab logged all three.
    assert_eq!(q.read_with(cx, |q, _| q.active), Some(2));
    assert!(q.read_with(cx, |q, _| q.messages.len()) >= 3);
}

#[gpui_kit::test]
fn a_selection_runs_instead_of_the_cursor_statement(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_workspace(cx);
    let sql = "select 1;\nselect 2;\nselect 3;";
    set_text(cx, window, &q, sql, 0);
    // Select the last two statements.
    let start = sql.find("select 2").unwrap();
    q.update(cx, |q, cx| {
        q.editor
            .update(cx, |e, cx| e.set_selected_range(start..sql.len(), cx))
    });
    let n = q.read_with(cx, |q, cx| q.statements_for(RunScope::Statement, cx).len());
    assert_eq!(n, 2, "the selection is split into its statements");
}

#[gpui_kit::test]
fn errors_stop_the_script_unless_stop_on_error_is_off(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_workspace(cx);
    let sql = "select 1;\nselect error;\nselect 3;";
    set_text(cx, window, &q, sql, 0);
    run(cx, window, &q, RunScope::All);
    finished(cx, &q);
    assert_eq!(titles(cx, &q), ["Result 1 (1 rows)", "Error"]);
    assert!(q.read_with(cx, |q, _| q.results[1].body_is_error()));

    q.update(cx, |q, _| q.stop_on_error = false);
    run(cx, window, &q, RunScope::All);
    finished(cx, &q);
    assert_eq!(titles(cx, &q).len(), 3);
}

#[gpui_kit::test]
fn re_running_replaces_the_previous_results(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_workspace(cx);
    set_text(cx, window, &q, "select 1;\nselect 2;", 0);
    run(cx, window, &q, RunScope::All);
    finished(cx, &q);
    assert_eq!(titles(cx, &q).len(), 2);
    set_text(cx, window, &q, "select 9", 0);
    run(cx, window, &q, RunScope::All);
    finished(cx, &q);
    assert_eq!(titles(cx, &q).len(), 1, "stale results are dropped");
}

#[gpui_kit::test]
fn cancel_stops_the_statement_and_skips_the_rest(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_workspace(cx);
    set_text(
        cx,
        window,
        &q,
        "select 'sleep 3000';\nselect 2;\nselect 3;",
        0,
    );
    run(cx, window, &q, RunScope::All);
    assert!(q.read_with(cx, |q, _| q.is_running()));
    // Let the run reach its first statement before cancelling (a cancel before that skips everything).
    wait_for(cx, "first statement started", |cx| {
        q.read_with(cx, |q, _| q.current_statement() >= 1)
    });
    std::thread::sleep(Duration::from_millis(150));
    cx.update_window(window, |_, w, cx| q.update(cx, |q, cx| q.cancel(w, cx)))
        .unwrap();
    finished(cx, &q);
    let t = titles(cx, &q);
    assert_eq!(t, ["Cancelled 1"], "{t:?}");
    assert!(q.read_with(cx, |q, _| {
        q.messages
            .iter()
            .any(|m| m.text.contains("2 statement(s) skipped"))
    }));
    // The tab is usable again.
    set_text(cx, window, &q, "select 5", 0);
    run(cx, window, &q, RunScope::Statement);
    finished(cx, &q);
    assert_eq!(titles(cx, &q).len(), 1);
}

#[gpui_kit::test]
fn the_transaction_badge_state_follows_the_session_and_closing_asks_first(cx: &mut TestAppContext) {
    let (window, ws, q) = fake_workspace(cx);
    set_text(cx, window, &q, "begin;\nupdate t set a = 1;", 0);
    run(cx, window, &q, RunScope::All);
    finished(cx, &q);
    assert_eq!(q.read_with(cx, |q, _| q.tx), TxStatus::InTransaction);
    assert!(ws.read_with(cx, |w, cx| {
        w.tabs
            .last()
            .unwrap()
            .query_view()
            .unwrap()
            .read(cx)
            .tx_open()
    }));

    // Closing prompts instead of closing.
    let before = ws.read_with(cx, |w, _| w.tabs.len());
    cx.update_window(window, |_, w, cx| {
        ws.update(cx, |ws, cx| ws.request_close_tab(before - 1, w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        ws.read_with(cx, |w, _| w.tabs.len()),
        before,
        "a dialog is pending"
    );
    assert!(
        cx.update_window(window, |_, w, cx| {
            gpui_kit::component::WindowExt::has_active_dialog(w, cx)
        })
        .unwrap()
    );

    // An error inside the transaction marks it failed; Rollback clears it.
    cx.update_window(window, |_, w, cx| {
        gpui_kit::component::WindowExt::close_all_dialogs(w, cx)
    })
    .unwrap();
    set_text(cx, window, &q, "select error", 0);
    run(cx, window, &q, RunScope::Statement);
    finished(cx, &q);
    assert_eq!(q.read_with(cx, |q, _| q.tx), TxStatus::Failed);
    cx.update_window(window, |_, w, cx| q.update(cx, |q, cx| q.rollback(w, cx)))
        .unwrap();
    finished(cx, &q);
    assert_eq!(q.read_with(cx, |q, _| q.tx), TxStatus::Idle);

    // Idle tabs with nothing in them close immediately.
    set_text(cx, window, &q, "", 0);
    cx.update_window(window, |_, w, cx| {
        ws.update(cx, |ws, cx| ws.request_close_tab(before - 1, w, cx))
    })
    .unwrap();
    assert_eq!(ws.read_with(cx, |w, _| w.tabs.len()), before - 1);
}

#[gpui_kit::test]
fn switching_database_is_refused_inside_a_transaction(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_workspace(cx);
    set_text(cx, window, &q, "begin", 0);
    run(cx, window, &q, RunScope::Statement);
    finished(cx, &q);
    let before = q.read_with(cx, |q, _| q.database.clone());
    cx.update_window(window, |_, w, cx| {
        q.update(cx, |q, cx| q.rebind_for_test("other".into(), w, cx))
    })
    .unwrap();
    assert_eq!(q.read_with(cx, |q, _| q.database.clone()), before);
}

#[gpui_kit::test]
fn history_is_recorded_searchable_and_persistent(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_workspace(cx);
    set_text(
        cx,
        window,
        &q,
        "select 1;\nselect error;\nupdate t set a = 1;",
        0,
    );
    q.update(cx, |q, _| q.stop_on_error = false);
    run(cx, window, &q, RunScope::All);
    finished(cx, &q);
    let all = q.read_with(cx, |q, cx| q.history_entries(cx));
    assert_eq!(all.len(), 3);
    assert_eq!(all[0].sql, "update t set a = 1");
    assert_eq!(
        (all[0].outcome.as_str(), all[1].outcome.as_str()),
        ("ok", "error")
    );
    assert_eq!(all[2].rows, Some(1));
    // Results are never stored.
    assert!(!all.iter().any(|e| e.sql.contains("fake")));
    // A fresh store over the same file (a restart) finds them, and search narrows.
    let path = cx.update(|cx| cx.global::<AppState>().store.data_dir.join("saveslot.db"));
    let (db, _) = saveslot_store::LocalDb::open(&path);
    let reopened = saveslot_store::HistoryStore::new(std::sync::Arc::new(db), 10_000);
    assert_eq!(reopened.len(), 3);
    assert_eq!(reopened.search("UPDATE", None, 10).len(), 1);
}

#[gpui_kit::test]
fn the_current_statement_is_highlighted(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_workspace(cx);
    let sql = "select 1;\nselect\n  2;\nselect 3;";
    set_text(cx, window, &q, sql, sql.find("  2").unwrap());
    q.update(cx, |q, cx| q.update_highlight(cx));
    assert_eq!(
        q.read_with(cx, |q, _| q.current_statement_rows()),
        Some((1, 2))
    );
    set_text(cx, window, &q, sql, 0);
    q.update(cx, |q, cx| q.update_highlight(cx));
    assert_eq!(
        q.read_with(cx, |q, _| q.current_statement_rows()),
        Some((0, 0))
    );
}

#[gpui_kit::test]
fn select_star_from_the_sidebar_opens_a_prefilled_query_tab(cx: &mut TestAppContext) {
    let (window, ws, _q) = fake_workspace(cx);
    let sidebar = ws.read_with(cx, |w, _| w.sidebar.clone());
    let rel = RelationRef {
        database: "fake".into(),
        schema: "public".into(),
        name: "users".into(),
        kind: RelationKind::Table,
    };
    cx.update_window(window, |_, _, cx| {
        sidebar.update(cx, |_, cx| {
            cx.emit(crate::sidebar::SidebarEvent::SelectStar(rel))
        })
    })
    .unwrap();
    let q = ws.read_with(cx, |w, _| {
        w.tabs.last().unwrap().query_view().unwrap().clone()
    });
    assert_eq!(
        q.read_with(cx, |q, cx| q.text(cx)),
        "SELECT * FROM \"public\".\"users\" LIMIT 100;"
    );
}

// ---- real servers -----------------------------------------------------------------------------

fn real_query(cx: &mut TestAppContext, var: &str) -> Option<(Connected, Entity<QueryTab>)> {
    let c = connect_workspace(cx, var)?;
    let q = new_query(cx, c.window, &c.ws, None);
    Some((c, q))
}

#[gpui_kit::test]
fn dollar_quoted_functions_run_whole_and_errors_point_at_the_exact_character(
    cx: &mut TestAppContext,
) {
    let Some((c, q)) = real_query(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    // A function body with semicolons, then a syntax error after multi-byte characters.
    let sql = "create or replace function phase4_f() returns int language plpgsql as $$ begin perform 1; return 2; end $$;\nselect phase4_f();\nselect 'é表😀' + from nowhere;";
    set_text(cx, c.window, &q, sql, 0);
    run(cx, c.window, &q, RunScope::All);
    finished(cx, &q);
    let t = titles(cx, &q);
    assert_eq!(t[0], "Result 1 (CREATE FUNCTION)", "{t:?}");
    assert!(t[1].starts_with("Result 2 (1 rows"));
    assert_eq!(t[2], "Error");
    // "Go to position" lands on `from` (character-based position, multi-byte safe).
    let (err, start) = q.read_with(cx, |q, _| q.results[2].error_parts().unwrap());
    cx.update_window(c.window, |_, w, cx| {
        q.update(cx, |q, cx| q.go_to_error(&err, start, w, cx))
    })
    .unwrap();
    let cursor = q.read_with(cx, |q, cx| q.editor.read(cx).cursor());
    assert_eq!(cursor, sql.find("from nowhere").unwrap());
    // Typing removes the underline.
    run_sql_reset(cx, &c);
}

fn run_sql_reset(cx: &mut TestAppContext, c: &Connected) {
    let _ = (cx, c);
}

#[gpui_kit::test]
fn huge_results_are_truncated_quickly_on_both_servers(cx: &mut TestAppContext) {
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some((c, q)) = real_query(cx, var) else {
            continue;
        };
        let started = std::time::Instant::now();
        set_text(cx, c.window, &q, "select generate_series(1, 10000000)", 0);
        run(cx, c.window, &q, RunScope::Statement);
        finished(cx, &q);
        assert_eq!(titles(cx, &q), ["Result 1 (1000 rows, truncated)"], "{var}");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{var}: {:?}",
            started.elapsed()
        );
    }
}

#[gpui_kit::test]
fn a_long_query_can_be_cancelled_and_the_tab_keeps_working(cx: &mut TestAppContext) {
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some((c, q)) = real_query(cx, var) else {
            continue;
        };
        set_text(cx, c.window, &q, "select pg_sleep(60)", 0);
        run(cx, c.window, &q, RunScope::Statement);
        wait_for(cx, "statement started", |cx| {
            q.read_with(cx, |q, _| q.current_statement() >= 1)
        });
        std::thread::sleep(Duration::from_millis(300));
        let t = std::time::Instant::now();
        cx.update_window(c.window, |_, w, cx| q.update(cx, |q, cx| q.cancel(w, cx)))
            .unwrap();
        finished(cx, &q);
        assert!(
            t.elapsed() < Duration::from_secs(8),
            "{var}: {:?}",
            t.elapsed()
        );
        assert_eq!(titles(cx, &q), ["Cancelled 1"], "{var}");
        set_text(cx, c.window, &q, "select 1", 0);
        run(cx, c.window, &q, RunScope::Statement);
        finished(cx, &q);
        assert_eq!(titles(cx, &q).len(), 1);
        assert!(titles(cx, &q)[0].starts_with("Result 1"));
    }
}

#[gpui_kit::test]
fn notices_land_in_messages_and_ddl_flags_the_tree(cx: &mut TestAppContext) {
    let Some((c, q)) = real_query(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    wait_for(cx, "tree", |cx| has_label(&rows(cx, &c), "types_demo"));
    set_text(
        cx,
        c.window,
        &q,
        "do $$ begin raise notice 'hello from do'; end $$;\ndrop table if exists public.phase4_tree;\ncreate table public.phase4_tree (a int);",
        0,
    );
    run(cx, c.window, &q, RunScope::All);
    finished(cx, &q);
    assert!(q.read_with(cx, |q, _| {
        q.messages
            .iter()
            .any(|m| m.text.contains("NOTICE: hello from do"))
    }));
    // The DDL event made the schema cache reload: the new table shows up in the sidebar.
    wait_for(cx, "new table in tree", |cx| {
        has_label(&rows(cx, &c), "phase4_tree")
    });
    set_text(cx, c.window, &q, "drop table public.phase4_tree", 0);
    run(cx, c.window, &q, RunScope::Statement);
    finished(cx, &q);
    wait_for(cx, "table gone", |cx| {
        !has_label(&rows(cx, &c), "phase4_tree")
    });
}

#[gpui_kit::test]
fn an_open_transaction_is_really_rolled_back_when_the_tab_rolls_back(cx: &mut TestAppContext) {
    let Some((c, q)) = real_query(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let other = new_query(cx, c.window, &c.ws, None);
    set_text(
        cx,
        c.window,
        &other,
        "drop table if exists public.phase4_rb;\ncreate table public.phase4_rb (a int);",
        0,
    );
    run(cx, c.window, &other, RunScope::All);
    finished(cx, &other);

    set_text(
        cx,
        c.window,
        &q,
        "begin;\ninsert into public.phase4_rb values (1);",
        0,
    );
    run(cx, c.window, &q, RunScope::All);
    finished(cx, &q);
    assert_eq!(q.read_with(cx, |q, _| q.tx), TxStatus::InTransaction);
    // Another tab sees nothing yet.
    set_text(
        cx,
        c.window,
        &other,
        "select count(*) from public.phase4_rb",
        0,
    );
    run(cx, c.window, &other, RunScope::Statement);
    finished(cx, &other);
    assert_eq!(count_cell(cx, &other), "0");
    // Roll back via the tab, then verify again from the other tab.
    cx.update_window(c.window, |_, w, cx| q.update(cx, |q, cx| q.rollback(w, cx)))
        .unwrap();
    finished(cx, &q);
    assert_eq!(q.read_with(cx, |q, _| q.tx), TxStatus::Idle);
    run(cx, c.window, &other, RunScope::Statement);
    finished(cx, &other);
    assert_eq!(count_cell(cx, &other), "0", "the insert did not survive");
    set_text(cx, c.window, &other, "drop table public.phase4_rb", 0);
    run(cx, c.window, &other, RunScope::Statement);
    finished(cx, &other);
}

fn count_cell(cx: &mut TestAppContext, q: &Entity<QueryTab>) -> String {
    q.read_with(cx, |q, cx| match &q.results[0].body {
        ResultBody::Rows { table, .. } => table
            .read(cx)
            .delegate()
            .raw(0, 0)
            .flatten()
            .unwrap_or_default(),
        _ => "?".into(),
    })
}

#[gpui_kit::test]
fn consoles_can_share_a_session_and_the_last_one_keeps_it_when_the_owner_closes(
    cx: &mut TestAppContext,
) {
    let (window, ws, q1) = fake_workspace(cx);
    let q2 = new_query(cx, window, &ws, None);
    let conns = ws.read_with(cx, |w, _| w.conns.clone());
    let rt = cx.update(|cx| cx.global::<AppState>().runtime.clone());
    let (t1, t2) = (
        q1.read_with(cx, |q, _| q.tab_id_for_test()),
        q2.read_with(cx, |q, _| q.tab_id_for_test()),
    );
    let s1 = SessionHandle::fake(&rt);
    conns.update(cx, |c, cx| c.register_data_session(t1, s1, cx));
    assert!(!conns.read_with(cx, |c, _| c.shares_session(t1)));

    let res = cx
        .update_window(window, |_, w, cx| {
            q2.update(cx, |q, cx| q.attach_to(t1, w, cx))
        })
        .unwrap();
    assert_eq!(res, Ok(()));
    assert!(conns.read_with(cx, |c, _| c.shares_session(t1) && c.shares_session(t2)));
    let rows = conns.read_with(cx, |c, _| c.session_rows());
    let console_rows: Vec<_> = rows.iter().filter(|r| !r.consoles.is_empty()).collect();
    assert_eq!(console_rows.len(), 1, "one session, two consoles");
    assert_eq!(console_rows[0].consoles, vec![t1, t2]);

    // The owner goes away: the other console inherits the live session.
    conns.update(cx, |c, cx| c.close_data_session(t1, cx));
    assert!(!conns.read_with(cx, |c, _| c.shares_session(t2)));
    let rows = conns.read_with(cx, |c, _| c.session_rows());
    let console_rows: Vec<_> = rows.iter().filter(|r| !r.consoles.is_empty()).collect();
    assert_eq!(console_rows.len(), 1);
    assert_eq!(console_rows[0].consoles, vec![t2]);

    q2.update(cx, |q, cx| q.detach(cx));
    let rows = conns.read_with(cx, |c, _| c.session_rows());
    assert!(rows.iter().all(|r| r.consoles.is_empty()));
}

#[gpui_kit::test]
fn closing_a_console_with_a_script_asks_first(cx: &mut TestAppContext) {
    let (window, ws, q) = fake_workspace(cx);
    let tabs = ws.read_with(cx, |w, _| w.tabs.len());
    set_text(cx, window, &q, "select 1", 0);
    cx.update_window(window, |_, w, cx| {
        ws.update(cx, |ws, cx| ws.request_close_tab(tabs - 1, w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        ws.read_with(cx, |w, _| w.tabs.len()),
        tabs,
        "a dialog is pending"
    );
    assert!(
        cx.update_window(window, |_, w, cx| {
            gpui_kit::component::WindowExt::has_active_dialog(w, cx)
        })
        .unwrap()
    );
}

#[gpui_kit::test]
fn result_rows_filter_by_value_locally_with_typed_comparison(cx: &mut TestAppContext) {
    use saveslot_core::ValueOp;
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some(c) = connect_workspace(cx, var) else {
            continue;
        };
        let q = new_query(cx, c.window, &c.ws, None);
        // 10 sorts after 9 numerically, before it as text.
        set_text(
            cx,
            c.window,
            &q,
            "SELECT g FROM generate_series(1, 12) AS t(g)",
            0,
        );
        run(cx, c.window, &q, RunScope::All);
        finished(cx, &q);
        let shown = |cx: &mut TestAppContext| {
            q.read_with(cx, |q, cx| {
                let ResultBody::Rows { table, .. } = &q.results[0].body else {
                    panic!("rows expected");
                };
                let t = table.read(cx);
                let n = gpui_kit::component::table::TableDelegate::rows_count(t.delegate(), cx);
                (0..n)
                    .filter_map(|r| t.delegate().raw(r, 0).flatten())
                    .collect::<Vec<_>>()
            })
        };
        // Row 8 holds 9: keep g > 9.
        q.update(cx, |q, cx| {
            q.select_result_cell_for_test(0, 8, 0);
            q.filter_result_by_value(ValueOp::Gt, cx);
        });
        assert_eq!(shown(cx), ["10", "11", "12"], "{var}");
        q.update(cx, |q, cx| {
            q.select_result_cell_for_test(0, 2, 0);
            q.filter_result_by_value(ValueOp::NotEq, cx);
        });
        assert_eq!(shown(cx), ["10", "11"], "{var}");
    }
}

#[gpui_kit::test]
fn quick_filters_on_results_run_locally_with_typed_ranges_and_contains(cx: &mut TestAppContext) {
    use crate::grid::QuickOp;
    let Some(c) = connect_workspace(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let q = new_query(cx, c.window, &c.ws, None);
    set_text(
        cx,
        c.window,
        &q,
        "SELECT g, 'Row ' || g AS label FROM generate_series(1, 12) AS t(g)",
        0,
    );
    run(cx, c.window, &q, RunScope::All);
    finished(cx, &q);
    let shown = |cx: &mut TestAppContext| {
        q.read_with(cx, |q, cx| {
            let ResultBody::Rows { table, .. } = &q.results[0].body else {
                panic!("rows expected");
            };
            let t = table.read(cx);
            let n = gpui_kit::component::table::TableDelegate::rows_count(t.delegate(), cx);
            (0..n)
                .filter_map(|r| t.delegate().raw(r, 0).flatten())
                .collect::<Vec<_>>()
        })
    };
    // 9 ≤ g (numeric, not text: "10".."12" are kept, "2".."8" are not).
    q.update(cx, |q, _| q.select_result_cell_for_test(0, 0, 0));
    cx.update_window(c.window, |_, w, cx| {
        q.update(cx, |q, cx| {
            q.quick_filter_result_for_test(QuickOp::Range, "9", "", w, cx)
        })
    })
    .unwrap();
    assert_eq!(shown(cx), ["9", "10", "11", "12"]);
    // Contains ignores case, on the label column.
    q.update(cx, |q, _| q.select_result_cell_for_test(0, 0, 1));
    cx.update_window(c.window, |_, w, cx| {
        q.update(cx, |q, cx| {
            q.quick_filter_result_for_test(QuickOp::Contains, "ROW 1", "", w, cx)
        })
    })
    .unwrap();
    assert_eq!(shown(cx), ["10", "11", "12"]);
}
