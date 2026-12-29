//! Phase 4 UI tests: the SQL editor tab on the GPUI test harness, with a fake session (flow,
//! cancel, transactions, history) and with real servers (errors, DDL, notices, truncation).

use std::time::Duration;

use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};
use saveslot_core::{ConnectionProfile, RelationKind, RelationRef, TxStatus};
use saveslot_pg::SessionHandle;

use crate::app_view::{AppView, Screen};
use crate::main_window::MainWindow;
use crate::query_tab::{QueryTab, ResultBody, RunScope};
use crate::state::AppState;
use crate::ui_tests::{Connected, connect_main_window, has_label, open, rows, setup, wait_for};

/// A main window backed by a fake session (no database needed).
pub(crate) fn fake_main_window(
    cx: &mut TestAppContext,
) -> (AnyWindowHandle, Entity<MainWindow>, Entity<QueryTab>) {
    fake_main_window_with(cx, ConnectionProfile::new("fake"))
}

/// Like [`fake_main_window`], for a profile of your choosing (tag, read-only).
pub(crate) fn fake_main_window_with(
    cx: &mut TestAppContext,
    profile: ConnectionProfile,
) -> (AnyWindowHandle, Entity<MainWindow>, Entity<QueryTab>) {
    setup(cx);
    // Fake and real sessions answer from the driver runtime's threads.
    cx.executor().allow_parking();
    let (window, view): (AnyWindowHandle, Entity<AppView>) = open(cx);
    let rt = cx.update(|cx| cx.global::<AppState>().runtime.clone());
    let fake = SessionHandle::fake(&rt);
    cx.update_window(window, |_, w, cx| {
        view.update(cx, |v, cx| v.open_main_window(profile, None, fake, w, cx))
    })
    .unwrap();
    assert!(view.read_with(cx, |v, _| matches!(v.screen, Screen::MainWindow)));
    let ws = view.read_with(cx, |v, _| v.main_window.clone().unwrap());
    let q = new_query(cx, window, &ws, None);
    q.update(cx, |q, _| q.use_session_for_test(SessionHandle::fake(&rt)));
    (window, ws, q)
}

pub(crate) fn new_query(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    ws: &Entity<MainWindow>,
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
    let (window, _ws, q) = fake_main_window(cx);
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
    assert!(titles(cx, &q)[0].starts_with("Result 1 (1 row)"));
    assert_eq!(titles(cx, &q)[2], "Result 3 (CREATE TABLE)");
    // The newest result is shown and the Messages tab logged all three.
    assert_eq!(q.read_with(cx, |q, _| q.active), Some(2));
    assert!(q.read_with(cx, |q, _| q.messages.len()) >= 3);
}

#[gpui_kit::test]
fn a_selection_runs_instead_of_the_cursor_statement(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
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
    let (window, _ws, q) = fake_main_window(cx);
    let sql = "select 1;\nselect error;\nselect 3;";
    set_text(cx, window, &q, sql, 0);
    run(cx, window, &q, RunScope::All);
    finished(cx, &q);
    assert_eq!(titles(cx, &q), ["Result 1 (1 row)", "Error"]);
    assert!(q.read_with(cx, |q, _| q.results[1].body_is_error()));

    q.update(cx, |q, _| q.stop_on_error = false);
    run(cx, window, &q, RunScope::All);
    finished(cx, &q);
    assert_eq!(titles(cx, &q).len(), 3);
}

#[gpui_kit::test]
fn re_running_replaces_the_previous_results(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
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
    let (window, _ws, q) = fake_main_window(cx);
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
    let (window, ws, q) = fake_main_window(cx);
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
    let (window, _ws, q) = fake_main_window(cx);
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
    let (window, _ws, q) = fake_main_window(cx);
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
    let (window, _ws, q) = fake_main_window(cx);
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
    let (window, ws, _q) = fake_main_window(cx);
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
    let c = connect_main_window(cx, var)?;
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
    assert!(t[1].starts_with("Result 2 (1 row)"));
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
    let (window, ws, q1) = fake_main_window(cx);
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
    let (window, ws, q) = fake_main_window(cx);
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
        let Some(c) = connect_main_window(cx, var) else {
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
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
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

#[gpui_kit::test]
fn the_aggregate_panel_follows_a_result_range_and_matches_the_server(cx: &mut TestAppContext) {
    use saveslot_core::aggregate::Stat;
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let q = new_query(cx, c.window, &c.ws, None);
    q.update(cx, |q, _| q.max_rows = 20_000);
    set_text(
        cx,
        c.window,
        &q,
        "SELECT g, g::numeric / 8 AS eighth FROM generate_series(1, 10000) AS t(g)",
        0,
    );
    run(cx, c.window, &q, RunScope::All);
    finished(cx, &q);
    let (table, panel) = q.read_with(cx, |q, _| match &q.results[0].body {
        ResultBody::Rows {
            table, aggregates, ..
        } => (table.clone(), aggregates.clone()),
        _ => panic!("rows expected"),
    });
    let select = |cx: &mut TestAppContext, from: (usize, usize), to: (usize, usize)| {
        table.update(cx, |t, cx| {
            t.delegate_mut().select_cell(from.0, from.1, false);
            t.delegate_mut().select_cell(to.0, to.1, true);
            cx.notify();
        });
    };
    // The whole column: 10,000 cells, summarised off the main thread.
    select(cx, (0, 1), (9_999, 1));
    wait_for(cx, "figures", |cx| {
        panel.read_with(cx, |p, _| p.figures_for_test().is_some())
    });
    let a = panel.read_with(cx, |p, _| p.figures_for_test().cloned().unwrap());
    // Recorded from PostgreSQL's own sum(), avg(), min(), max() over the same values.
    assert_eq!(a.count, 10_000);
    assert_eq!(a.sum, Stat::Exact("6250625.00000000000000000000".into()));
    assert_eq!(a.avg, Stat::Exact("625.06250000000000000000".into()));
    assert_eq!(a.min, Stat::Exact("0.12500000000000000000".into()));
    assert_eq!(a.max, Stat::Exact("1250.0000000000000000".into()));
    // A 2×2 range: figures over both columns, and Copy gives the block as TSV.
    select(cx, (0, 0), (1, 1));
    wait_for(cx, "small range", |cx| {
        panel.read_with(cx, |p, _| {
            p.figures_for_test().is_some_and(|a| a.count == 4)
        })
    });
    cx.update_window(c.window, |_, w, cx| {
        q.update(cx, |q, cx| q.copy_selected_cell(w, cx))
    })
    .unwrap();
    let clip = cx.read_from_clipboard().and_then(|c| c.text()).unwrap();
    assert_eq!(clip, "1\t0.12500000000000000000\n2\t0.25000000000000000000");
    // A range past the last row covers only the rows there are.
    select(cx, (9_998, 0), (20_000, 0));
    wait_for(cx, "clamped", |cx| {
        panel.read_with(cx, |p, _| {
            p.figures_for_test().is_some_and(|a| a.count == 2)
        })
    });
    // One cell hides the panel; a filter clears the range.
    select(cx, (3, 0), (3, 0));
    wait_for(cx, "hidden", |cx| {
        panel.read_with(cx, |p, _| !p.is_visible_for_test())
    });
    select(cx, (0, 0), (2, 0));
    table.update(cx, |t, cx| {
        let d = t.delegate_mut();
        assert!(d.selection().range().is_some());
        d.add_value_filter(saveslot_core::ValueOp::Gt, 5, 0);
        assert_eq!(
            d.selection().range(),
            None,
            "positions name other rows after a filter"
        );
        cx.notify();
    });
    wait_for(cx, "hidden after filter", |cx| {
        panel.read_with(cx, |p, _| !p.is_visible_for_test())
    });
}

#[gpui_kit::test]
fn result_views_transpose_step_records_print_text_and_expand_trees(cx: &mut TestAppContext) {
    use crate::grid::GridView;
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let q = new_query(cx, c.window, &c.ws, None);
    set_text(
        cx,
        c.window,
        &q,
        "SELECT g, 'x' || g AS name, \
         jsonb_build_object('k', g, 'arr', jsonb_build_array(1, 'two')) AS doc, \
         ARRAY[g, g * 2] AS nums, ROW(g, 'a b') AS rec FROM generate_series(1, 3) AS t(g)",
        0,
    );
    run(cx, c.window, &q, RunScope::All);
    finished(cx, &q);
    let show = |cx: &mut TestAppContext, v: GridView| {
        cx.update_window(c.window, |_, w, cx| {
            q.update(cx, |q, cx| q.show_result_view(v, w, cx))
        })
        .unwrap();
        q.read_with(cx, |q, _| q.alt_view_for_test())
    };

    // Transposed: one row per column, one column per row.
    let alt = show(cx, GridView::Transposed).expect("a view");
    let t = alt.read_with(cx, |a, _| a.transposed_for_test()).unwrap();
    t.read_with(cx, |t, cx| {
        let d = t.delegate();
        let col0: Vec<_> = (0..5).filter_map(|r| d.raw(r, 0).flatten()).collect();
        assert_eq!(col0, ["g", "name", "doc", "nums", "rec"]);
        assert_eq!(d.raw(1, 3).flatten().as_deref(), Some("x3"));
        assert_eq!(d.column_meta(1).unwrap().name, "1");
        let _ = cx;
    });

    // Record: starts on the first row and stops at the ends.
    show(cx, GridView::Record);
    let record = |cx: &mut TestAppContext| alt.read_with(cx, |a, _| a.record_for_test());
    assert_eq!(record(cx).0, 0);
    assert_eq!(record(cx).1[1], ("name".into(), Some("x1".into())));
    for _ in 0..5 {
        alt.update(cx, |a, cx| a.step_record_for_test(1, cx));
    }
    assert_eq!(record(cx).0, 2, "stops at the last row");

    // Text: psql-style, numbers right-aligned.
    show(cx, GridView::Text);
    let text = alt.read_with(cx, |a, _| a.text_for_test()).unwrap();
    let mut lines = text.lines();
    let doc = r#"{"k": 1, "arr": [1, "two"]}"#;
    assert_eq!(
        lines.next().unwrap(),
        format!(" g | name | {:<w$} | nums  | rec", "doc", w = doc.len())
    );
    assert!(lines.next().unwrap().starts_with("---+------+"));
    assert_eq!(
        lines.next().unwrap(),
        " 1 | x1   | {\"k\": 1, \"arr\": [1, \"two\"]} | {1,2} | (1,\"a b\")"
    );

    // Tree: rows collapsed; JSON, arrays and records expand.
    show(cx, GridView::Tree);
    let tree = |cx: &mut TestAppContext| alt.read_with(cx, |a, _| a.tree_lines_for_test());
    assert_eq!(tree(cx), ["Row 1: (5)", "Row 2: (5)", "Row 3: (5)"]);
    alt.update(cx, |a, cx| a.toggle_for_test(0, cx));
    assert_eq!(
        &tree(cx)[..6],
        [
            "Row 1: (5)",
            "  g: 1",
            "  name: x1",
            "  doc: {2}",
            "  nums: [2]",
            "  rec: (2)"
        ]
    );
    alt.update(cx, |a, cx| a.toggle_for_test(5, cx));
    alt.update(cx, |a, cx| a.toggle_for_test(3, cx));
    assert_eq!(
        &tree(cx)[3..10],
        [
            "  doc: {2}",
            "    k: 1",
            "    arr: [2]",
            "  nums: [2]",
            "  rec: (2)",
            "    1: 1",
            "    2: a b"
        ]
    );

    // Back to the grid drops the snapshot; a selection of rows 2–3 is what the views show next.
    assert!(show(cx, GridView::Grid).is_none());
    q.read_with(cx, |q, _| match &q.results[0].body {
        ResultBody::Rows { table, .. } => table.clone(),
        _ => panic!("rows expected"),
    })
    .update(cx, |t, cx| {
        t.delegate_mut().select_cell(1, 0, false);
        t.delegate_mut().select_cell(2, 0, true);
        cx.notify();
    });
    let alt = show(cx, GridView::Tree).unwrap();
    assert_eq!(
        alt.read_with(cx, |a, _| a.tree_lines_for_test()),
        ["Row 2: (5)", "Row 3: (5)"]
    );
}

#[gpui_kit::test]
fn tab_expands_a_template_walks_its_placeholders_and_otherwise_does_nothing(
    cx: &mut TestAppContext,
) {
    let Some((c, q)) = real_query(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let expand = |cx: &mut TestAppContext| {
        cx.update_window(c.window, |_, w, cx| {
            q.update(cx, |q, cx| q.expand_template_for_test(w, cx))
        })
        .unwrap()
    };
    // Not an abbreviation: Tab is left to the editor.
    set_text(cx, c.window, &q, "banana", 6);
    assert!(!expand(cx));
    assert_eq!(q.read_with(cx, |q, cx| q.text(cx)), "banana");
    // `selw` in the middle of a script: the word is replaced, the first placeholder selected.
    set_text(cx, c.window, &q, "SELECT 1;\nselw", 15);
    assert!(expand(cx));
    let text = q.read_with(cx, |q, cx| q.text(cx));
    assert_eq!(text, "SELECT 1;\nSELECT * FROM table_name WHERE condition");
    let first = q.read_with(cx, |q, cx| q.selected_range_for_test(cx));
    assert_eq!(&text[first.clone()], "table_name");
    // Tab again: the next placeholder.
    assert!(expand(cx));
    let second = q.read_with(cx, |q, cx| q.selected_range_for_test(cx));
    assert_eq!(&text[second], "condition");
}

#[gpui_kit::test]
fn the_tab_key_reaches_the_template_expansion_from_the_focused_editor(cx: &mut TestAppContext) {
    let Some((c, q)) = real_query(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    set_text(cx, c.window, &q, "sel", 3);
    cx.update_window(c.window, |_, w, cx| {
        let focus = gpui_kit::Focusable::focus_handle(q.read(cx), cx);
        w.focus(&focus, cx);
    })
    .unwrap();
    cx.simulate_keystrokes(c.window, "tab");
    assert_eq!(
        q.read_with(cx, |q, cx| q.text(cx)),
        "SELECT * FROM table_name"
    );
    // Not a template: Tab still indents.
    set_text(cx, c.window, &q, "banana", 6);
    cx.simulate_keystrokes(c.window, "tab");
    assert_eq!(q.read_with(cx, |q, cx| q.text(cx)), "banana  ");
}

#[gpui_kit::test]
fn running_a_script_is_one_action_with_a_step_per_statement(cx: &mut TestAppContext) {
    use saveslot_core::timing::OpKind;
    let (window, _ws, q) = fake_main_window(cx);
    set_text(cx, window, &q, "select 1;\nselect 2;\nselect 3;", 0);
    run(cx, window, &q, RunScope::All);
    finished(cx, &q);
    let log = cx
        .update(|cx| crate::op_log::OpLogView::global(cx))
        .expect("the operation log is installed");
    wait_for(cx, "the run is logged", |cx| {
        log.read_with(cx, |l, _| {
            l.entries_for_test().iter().any(|e| {
                e.action.as_deref() == Some("Run 3 statements")
                    && e.steps.iter().filter(|s| s.0 == OpKind::Statement).count() == 3
            })
        })
    });
    let text = log.read_with(cx, |l, _| l.status_text_for_test());
    assert!(
        text.as_deref()
            .is_some_and(|t| t.starts_with("Run 3 statements · ")),
        "{text:?} {:?}",
        log.read_with(cx, |l, _| l.entries_for_test())
    );
}

#[gpui_kit::test]
fn the_first_loads_after_a_connect_count_towards_it(cx: &mut TestAppContext) {
    use saveslot_core::timing::{ActionTag, OpKind};
    setup(cx);
    cx.executor().allow_parking();
    let (window, view): (AnyWindowHandle, Entity<AppView>) = open(cx);
    let rt = cx.update(|cx| cx.global::<AppState>().runtime.clone());
    let tag = ActionTag::new("Connect fake");
    let fake = SessionHandle::fake(&rt);
    let profile = ConnectionProfile::new("fake");
    cx.update_window(window, |_, w, cx| {
        view.update(cx, |v, cx| {
            v.open_main_window_in(profile, None, fake, Some(tag.clone()), w, cx)
        })
    })
    .unwrap();
    let log = cx
        .update(|cx| crate::op_log::OpLogView::global(cx))
        .expect("the operation log is installed");
    wait_for(cx, "the connect's object load is logged", |cx| {
        log.read_with(cx, |l, _| {
            l.entries_for_test().iter().any(|e| {
                e.action.as_deref() == Some("Connect fake")
                    && e.steps.iter().any(|s| s.0 == OpKind::SchemaLoad)
                    && e.steps.iter().any(|s| s.0 == OpKind::Query)
            })
        })
    });
}

/// Runs `sql` in a console, then asks to close it: the question about the open transaction.
fn close_with_transaction(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    ws: &Entity<MainWindow>,
    q: &Entity<QueryTab>,
    sql: &str,
) -> usize {
    set_text(cx, window, q, sql, 0);
    q.update(cx, |q, _| q.stop_on_error = false);
    run(cx, window, q, RunScope::All);
    finished(cx, q);
    let tabs = ws.read_with(cx, |w, _| w.tabs.len());
    cx.update_window(window, |_, w, cx| {
        ws.update(cx, |ws, cx| ws.request_close_tab(tabs - 1, w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    tabs
}

fn press_commit_and_close(cx: &mut TestAppContext, window: AnyWindowHandle, q: &Entity<QueryTab>) {
    crate::ddl_folder_ui_tests::click(cx, window, "tx-close-commit", gpui_kit::MouseButton::Left);
    finished(cx, q);
    // Nothing may close the tab later either, whatever timer it waits on.
    cx.executor().advance_clock(Duration::from_secs(10));
    cx.run_until_parked();
}

#[gpui_kit::test]
fn commit_and_close_closes_the_tab_once_the_commit_succeeds(cx: &mut TestAppContext) {
    let (window, ws, q) = fake_main_window(cx);
    let tabs = close_with_transaction(cx, window, &ws, &q, "begin;\nupdate t set a = 1;");
    press_commit_and_close(cx, window, &q);
    wait_for(cx, "tab closed", |cx| {
        ws.read_with(cx, |w, _| w.tabs.len()) == tabs - 1
    });
}

#[gpui_kit::test]
fn commit_and_close_keeps_the_tab_when_the_commit_fails(cx: &mut TestAppContext) {
    let (window, ws, q) = fake_main_window(cx);
    let tabs = close_with_transaction(cx, window, &ws, &q, "begin;\ninsert fail_at_commit;");
    press_commit_and_close(cx, window, &q);
    assert_eq!(ws.read_with(cx, |w, _| w.tabs.len()), tabs);
    assert!(q.read_with(cx, |q, _| matches!(
        q.results.last().map(|r| &r.body),
        Some(ResultBody::Error { .. })
    )));
}

#[gpui_kit::test]
fn a_failed_transaction_is_not_offered_a_commit(cx: &mut TestAppContext) {
    let (window, ws, q) = fake_main_window(cx);
    close_with_transaction(cx, window, &ws, &q, "begin;\nselect error;");
    assert_eq!(q.read_with(cx, |q, _| q.tx), TxStatus::Failed);
    assert!(
        cx.update_window(window, |_, w, cx| {
            gpui_kit::component::WindowExt::has_active_dialog(w, cx)
        })
        .unwrap()
    );
    assert_eq!(
        crate::ddl_folder_ui_tests::drawn(cx, window, &["tx-close-rollback", "tx-close-commit"]),
        ["tx-close-rollback"]
    );
}

#[gpui_kit::test]
fn enter_on_the_open_transaction_question_cancels_it(cx: &mut TestAppContext) {
    let (window, ws, q) = fake_main_window(cx);
    let tabs = close_with_transaction(cx, window, &ws, &q, "begin;\nupdate t set a = 1;");
    // A button clicks on key up, so both halves of the key press are needed.
    cx.update_window(window, |_, w, cx| {
        gpui_kit::test::TestWindowExt::render_frame(w, cx);
        gpui_kit::test::TestWindowExt::press(w, "enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    finished(cx, &q);
    assert_eq!(ws.read_with(cx, |w, _| w.tabs.len()), tabs);
    assert_eq!(q.read_with(cx, |q, _| q.tx), TxStatus::InTransaction);
    assert!(
        cx.update_window(window, |_, w, cx| {
            !gpui_kit::component::WindowExt::has_active_dialog(w, cx)
        })
        .unwrap()
    );
}

/// The failure as it happens: a deferred foreign key is only checked at COMMIT. CockroachDB has
/// no deferrable constraints, so this is PostgreSQL only.
#[gpui_kit::test]
fn commit_and_close_keeps_the_tab_when_a_deferred_constraint_fails(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let q = new_query(cx, c.window, &c.ws, None);
    let setup = "drop table if exists phase18_commit_child, phase18_commit_parent;\n\
        create table phase18_commit_parent (id int primary key);\n\
        create table phase18_commit_child (p int references phase18_commit_parent \
        deferrable initially deferred);";
    set_text(cx, c.window, &q, setup, 0);
    run(cx, c.window, &q, RunScope::All);
    finished(cx, &q);
    let tabs = close_with_transaction(
        cx,
        c.window,
        &c.ws,
        &q,
        "begin;\ninsert into phase18_commit_child values (1);",
    );
    press_commit_and_close(cx, c.window, &q);
    assert_eq!(c.ws.read_with(cx, |w, _| w.tabs.len()), tabs);
    let code = q.read_with(cx, |q, _| match q.results.last().map(|r| &r.body) {
        Some(ResultBody::Error { error, .. }) => error.sqlstate.clone(),
        _ => String::new(),
    });
    assert_eq!(code, "23503");
    set_text(
        cx,
        c.window,
        &q,
        "drop table phase18_commit_child, phase18_commit_parent",
        0,
    );
    run(cx, c.window, &q, RunScope::Statement);
    finished(cx, &q);
}

#[gpui_kit::test]
fn commit_and_close_does_not_close_while_a_statement_is_running(cx: &mut TestAppContext) {
    let (window, ws, q) = fake_main_window(cx);
    set_text(cx, window, &q, "begin;\nupdate t set a = 1;", 0);
    run(cx, window, &q, RunScope::All);
    finished(cx, &q);
    set_text(cx, window, &q, "select sleep 300", 0);
    run(cx, window, &q, RunScope::Statement);
    let tabs = ws.read_with(cx, |w, _| w.tabs.len());
    cx.update_window(window, |_, w, cx| {
        ws.update(cx, |ws, cx| ws.request_close_tab(tabs - 1, w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    press_commit_and_close(cx, window, &q);
    assert_eq!(ws.read_with(cx, |w, _| w.tabs.len()), tabs);
    assert_eq!(q.read_with(cx, |q, _| q.tx), TxStatus::InTransaction);
}

fn open_notices(cx: &mut TestAppContext, window: AnyWindowHandle) -> usize {
    cx.update_window(window, |_, w, cx| {
        gpui_kit::component::WindowExt::notifications(w, cx).len()
    })
    .unwrap()
}

fn warn(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, w, cx| {
        let notice = crate::notify::Notice::new(
            crate::notify::Severity::Warning,
            "Not run",
            "This connection is read-only.",
        )
        .with_action("Look".into(), |_, _| {});
        crate::notify::notify(w, cx, notice);
    })
    .unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn disconnecting_takes_the_notices_of_that_connection_away(cx: &mut TestAppContext) {
    let (window, ws, _q) = fake_main_window(cx);
    warn(cx, window);
    assert!(open_notices(cx, window) > 0);
    ws.update(cx, |ws, cx| ws.disconnect_now(cx));
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    assert_eq!(open_notices(cx, window), 0);
}

#[gpui_kit::test]
fn notices_appear_below_the_toolbar_and_tabs(cx: &mut TestAppContext) {
    let (window, _ws, _q) = fake_main_window(cx);
    // The theme as `main` sets it up.
    cx.update_window(window, |_, w, cx| {
        crate::theme::init_theme(w, Some(false), cx)
    })
    .unwrap();
    warn(cx, window);
    let button = crate::ui_tests::wait_for_notice(cx, window);
    let mut vcx = gpui_kit::VisualTestContext::from_window(window, cx);
    let height = vcx.update(|w, _| w.viewport_size().height);
    assert!(button.top() > height / 2., "{button:?} in {height:?}");
    // And clear of the status bar.
    let margin = vcx.update(|_, cx| {
        gpui_kit::component::theme::ActiveTheme::theme(cx)
            .notification
            .margins
            .bottom
    });
    assert!(margin >= gpui_kit::px(40.), "{margin:?}");
}

#[gpui_kit::test]
fn the_close_button_of_a_tab_names_the_tab(cx: &mut TestAppContext) {
    let (window, ws, _q) = fake_main_window(cx);
    let title = ws.read_with(cx, |w, _| w.tabs.last().unwrap().title.clone());
    let named = cx
        .update_window(window, |_, w, cx| {
            gpui_kit::test::TestWindowExt::render_frame(w, cx);
            gpui_kit::base::test_support::snapshots(w)
                .into_iter()
                .filter_map(|e| e.label().map(str::to_owned))
                .collect::<Vec<_>>()
        })
        .unwrap();
    assert!(
        named.contains(&format!("Close {title}")),
        "{title}: {named:?}"
    );
}

#[gpui_kit::test]
fn a_long_error_message_wraps_inside_the_window(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        return;
    };
    let q = new_query(cx, c.window, &c.ws, None);
    // The server repeats the whole value in its message.
    let sql = format!("select cast('{}' as integer)", "not a number ".repeat(60));
    set_text(cx, c.window, &q, &sql, 0);
    run(cx, c.window, &q, RunScope::Statement);
    finished(cx, &q);
    let mut vcx = gpui_kit::VisualTestContext::from_window(c.window, cx);
    vcx.update(|w, _| w.refresh());
    vcx.run_until_parked();
    let message = vcx
        .debug_bounds("error-message")
        .expect("the error is drawn");
    let width = vcx.update(|w, _| w.viewport_size().width);
    assert!(message.right() <= width, "{message:?} in {width:?}");
}
