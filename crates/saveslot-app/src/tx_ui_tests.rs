//! Phase 9 UI tests: transaction modes, isolation levels and savepoints in a console, on both servers.

use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};
use saveslot_core::{Isolation, TxMode};

use crate::data_ui_tests::run_sql;
use crate::query_tab::{QueryTab, RunScope};
use crate::query_ui_tests::{finished, new_query, run, set_text};
use crate::ui_tests::{Connected, connect_main_window};

const SERVERS: [&str; 2] = ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"];

fn console(cx: &mut TestAppContext, c: &Connected) -> Entity<QueryTab> {
    new_query(cx, c.window, &c.ws, None)
}

fn exec(cx: &mut TestAppContext, w: AnyWindowHandle, q: &Entity<QueryTab>, sql: &str) {
    set_text(cx, w, q, sql, 0);
    run(cx, w, q, RunScope::All);
    finished(cx, q);
}

fn tx(cx: &mut TestAppContext, q: &Entity<QueryTab>) -> (Option<usize>, Vec<String>) {
    q.read_with(cx, |q, _| q.tx_summary_for_test())
}

fn count(cx: &mut TestAppContext, var: &'static str, table: &str) -> i64 {
    crate::edit_ui_tests::db_rows(cx, var, &format!("select count(*)::text from {table}"))[0][0]
        .as_deref()
        .unwrap()
        .parse()
        .unwrap()
}

#[gpui_kit::test]
fn smart_mode_runs_reads_directly_and_opens_a_transaction_for_the_first_write(
    cx: &mut TestAppContext,
) {
    for var in SERVERS {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        run_sql(cx, var, "drop table if exists phase9_tx");
        run_sql(
            cx,
            var,
            "create table phase9_tx (id int primary key, note text)",
        );
        let q = console(cx, &c);
        q.update(cx, |q, _| q.tx_mode = TxMode::Smart);

        exec(cx, c.window, &q, "select 1");
        assert_eq!(
            tx(cx, &q).0,
            None,
            "{var}: a read does not open a transaction"
        );

        exec(cx, c.window, &q, "insert into phase9_tx values (1, 'a')");
        assert_eq!(tx(cx, &q).0, Some(1), "{var}: the write opened one");
        if var.contains("PG") {
            // CockroachDB makes a reader wait for another transaction's uncommitted write.
            assert_eq!(
                count(cx, var, "phase9_tx"),
                0,
                "{var}: uncommitted, invisible to others"
            );
        }
        // The console now stays in it: more statements, reads included, join the transaction.
        exec(cx, c.window, &q, "select * from phase9_tx");
        assert_eq!(tx(cx, &q).0, Some(2), "{var}");

        cx.update_window(c.window, |_, w, cx| q.update(cx, |q, cx| q.commit(w, cx)))
            .unwrap();
        finished(cx, &q);
        assert_eq!(tx(cx, &q).0, None, "{var}: commit ends it");
        assert_eq!(count(cx, var, "phase9_tx"), 1, "{var}");

        // And back to auto-commit for reads.
        exec(cx, c.window, &q, "select 1");
        assert_eq!(tx(cx, &q).0, None, "{var}");
        run_sql(cx, var, "drop table phase9_tx");
    }
}

#[gpui_kit::test]
fn manual_mode_opens_on_the_first_statement_and_auto_never_does(cx: &mut TestAppContext) {
    let var = SERVERS[0];
    let Some(c) = connect_main_window(cx, var) else {
        return;
    };
    let q = console(cx, &c);
    q.update(cx, |q, _| q.tx_mode = TxMode::Manual);
    exec(cx, c.window, &q, "select 1");
    assert_eq!(tx(cx, &q).0, Some(1), "even a read starts the transaction");
    cx.update_window(c.window, |_, w, cx| q.update(cx, |q, cx| q.rollback(w, cx)))
        .unwrap();
    finished(cx, &q);
    assert_eq!(tx(cx, &q).0, None);

    q.update(cx, |q, _| q.tx_mode = TxMode::Auto);
    exec(
        cx,
        c.window,
        &q,
        "select 1; create temp table phase9_auto (a int); select 2",
    );
    assert_eq!(tx(cx, &q).0, None, "auto-commit sends no BEGIN");
    // SET and friends are never wrapped, so they work in Manual mode too.
    q.update(cx, |q, _| q.tx_mode = TxMode::Manual);
    exec(cx, c.window, &q, "set application_name = 'x'");
    assert_eq!(tx(cx, &q).0, None, "SET is not wrapped");
}

#[gpui_kit::test]
fn production_consoles_default_to_smart(cx: &mut TestAppContext) {
    let var = SERVERS[0];
    let Some(c) = connect_main_window(cx, var) else {
        return;
    };
    assert_eq!(
        console(cx, &c).read_with(cx, |q, _| q.tx_mode),
        TxMode::Auto
    );
    c.conns
        .update(cx, |p, _| p.profile.color = saveslot_core::EnvTag::Prod);
    assert_eq!(
        console(cx, &c).read_with(cx, |q, _| q.tx_mode),
        TxMode::Smart
    );
}

#[gpui_kit::test]
fn the_isolation_level_is_applied_and_the_picker_follows_the_server(cx: &mut TestAppContext) {
    for var in SERVERS {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        let q = console(cx, &c);
        q.update(cx, |q, _| {
            q.tx_mode = TxMode::Manual;
            q.isolation = Isolation::Serializable;
        });
        set_text(cx, c.window, &q, "show transaction_isolation", 0);
        run(cx, c.window, &q, RunScope::Statement);
        finished(cx, &q);
        let shown = q
            .read_with(cx, |q, cx| q.first_cell_for_test(cx))
            .unwrap_or_default();
        assert_eq!(shown.to_lowercase(), "serializable", "{var}");
        // Manual mode left that transaction open; the level can only change outside one.
        cx.update_window(c.window, |_, w, cx| q.update(cx, |q, cx| q.rollback(w, cx)))
            .unwrap();
        finished(cx, &q);
        assert!(tx(cx, &q).0.is_none(), "{var}");
        // The menu offers only levels the engine supports; any other is refused.
        let caps = c.conns.read_with(cx, |p, _| p.session.info().capabilities);
        let allowed = Isolation::available(caps);
        q.update(cx, |q, _| q.isolation = Isolation::Default);
        for level in [
            Isolation::ReadCommitted,
            Isolation::RepeatableRead,
            Isolation::Serializable,
        ] {
            q.update(cx, |q, cx| q.set_isolation(level, cx));
            let now = q.read_with(cx, |q, _| q.isolation);
            assert!(allowed.contains(&now), "{var}: {now:?}");
            assert_eq!(now == level, allowed.contains(&level), "{var}: {level:?}");
        }
        // Inside a transaction the level is fixed.
        q.update(cx, |q, cx| q.set_isolation(Isolation::Default, cx));
        exec(cx, c.window, &q, "select 1");
        assert!(tx(cx, &q).0.is_some());
        let fixed = q.read_with(cx, |q, _| q.isolation);
        let other = *allowed.iter().find(|l| **l != fixed).unwrap_or(&fixed);
        q.update(cx, |q, cx| q.set_isolation(other, cx));
        assert_eq!(q.read_with(cx, |q, _| q.isolation), fixed, "{var}");
        cx.update_window(c.window, |_, w, cx| q.update(cx, |q, cx| q.rollback(w, cx)))
            .unwrap();
        finished(cx, &q);
    }
}

#[gpui_kit::test]
fn savepoints_roll_back_part_of_a_transaction(cx: &mut TestAppContext) {
    for var in SERVERS {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        run_sql(cx, var, "drop table if exists phase9_sp");
        run_sql(cx, var, "create table phase9_sp (id int primary key)");
        let q = console(cx, &c);
        q.update(cx, |q, _| q.tx_mode = TxMode::Manual);
        exec(cx, c.window, &q, "insert into phase9_sp values (1)");
        cx.update_window(c.window, |_, w, cx| {
            q.update(cx, |q, cx| q.create_savepoint(w, cx))
        })
        .unwrap();
        finished(cx, &q);
        assert_eq!(tx(cx, &q).1, ["sp_1"], "{var}");
        exec(cx, c.window, &q, "insert into phase9_sp values (2)");
        cx.update_window(c.window, |_, w, cx| {
            q.update(cx, |q, cx| q.create_savepoint(w, cx))
        })
        .unwrap();
        finished(cx, &q);
        assert_eq!(tx(cx, &q).1, ["sp_1", "sp_2"], "{var}");
        exec(cx, c.window, &q, "insert into phase9_sp values (3)");
        cx.update_window(c.window, |_, w, cx| {
            q.update(cx, |q, cx| q.rollback_to_savepoint("sp_1", w, cx))
        })
        .unwrap();
        finished(cx, &q);
        assert_eq!(tx(cx, &q).1, ["sp_1"], "{var}: later savepoints are gone");
        assert!(tx(cx, &q).0.is_some(), "{var}: still in the transaction");
        cx.update_window(c.window, |_, w, cx| q.update(cx, |q, cx| q.commit(w, cx)))
            .unwrap();
        finished(cx, &q);
        assert!(tx(cx, &q).1.is_empty(), "{var}: committing clears them");
        assert_eq!(
            count(cx, var, "phase9_sp"),
            1,
            "{var}: only the row before the savepoint survived"
        );
        run_sql(cx, var, "drop table phase9_sp");
    }
}

const MYSQL_SERVERS: [&str; 2] = ["SAVESLOT_TEST_MYSQL_URL", "SAVESLOT_TEST_MARIADB_URL"];

#[gpui_kit::test]
fn a_manual_console_on_mysql_opens_its_transaction_and_names_savepoints_with_backticks(
    cx: &mut TestAppContext,
) {
    for var in MYSQL_SERVERS {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        let session = c.conns.read_with(cx, |p, _| p.session.clone());
        let ddl = |cx: &mut TestAppContext, sql: &str| {
            assert!(
                crate::table_dialog_ui_tests::run_sql(cx, &session, sql),
                "{var}: {sql}"
            );
        };
        ddl(cx, "DROP TABLE IF EXISTS phase16_tx_ui");
        ddl(
            cx,
            "CREATE TABLE phase16_tx_ui (id INT PRIMARY KEY) ENGINE=InnoDB",
        );
        let q = console(cx, &c);
        q.update(cx, |q, _| {
            q.tx_mode = TxMode::Manual;
            q.isolation = Isolation::Serializable;
        });
        // Two statements open it (`SET TRANSACTION …`, then `START TRANSACTION`), both run.
        exec(cx, c.window, &q, "INSERT INTO phase16_tx_ui VALUES (1)");
        assert_eq!(tx(cx, &q).0, Some(1), "{var}: the write opened one");
        cx.update_window(c.window, |_, w, cx| {
            q.update(cx, |q, cx| q.create_savepoint(w, cx))
        })
        .unwrap();
        finished(cx, &q);
        assert_eq!(
            tx(cx, &q).1,
            ["sp_1"],
            "{var}: the savepoint was sent with backticks"
        );
        exec(cx, c.window, &q, "INSERT INTO phase16_tx_ui VALUES (2)");
        cx.update_window(c.window, |_, w, cx| {
            q.update(cx, |q, cx| q.rollback_to_savepoint("sp_1", w, cx))
        })
        .unwrap();
        finished(cx, &q);
        assert!(tx(cx, &q).0.is_some(), "{var}: still in the transaction");
        cx.update_window(c.window, |_, w, cx| q.update(cx, |q, cx| q.commit(w, cx)))
            .unwrap();
        finished(cx, &q);
        assert_eq!(tx(cx, &q).0, None, "{var}: commit ends it");
        exec(cx, c.window, &q, "SELECT count(*) FROM phase16_tx_ui");
        let counted = q
            .read_with(cx, |q, cx| q.first_cell_for_test(cx))
            .unwrap_or_default();
        assert_eq!(
            counted, "1",
            "{var}: only the row before the savepoint survived"
        );
        cx.update_window(c.window, |_, w, cx| q.update(cx, |q, cx| q.rollback(w, cx)))
            .unwrap();
        finished(cx, &q);
        ddl(cx, "DROP TABLE phase16_tx_ui");
    }
}

#[gpui_kit::test]
fn a_script_with_delimiter_runs_a_trigger_definition_as_one_statement(cx: &mut TestAppContext) {
    for var in MYSQL_SERVERS {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        let session = c.conns.read_with(cx, |p, _| p.session.clone());
        let ddl = |cx: &mut TestAppContext, sql: &str| {
            assert!(
                crate::table_dialog_ui_tests::run_sql(cx, &session, sql),
                "{var}: {sql}"
            );
        };
        ddl(cx, "DROP TABLE IF EXISTS phase16_delim");
        ddl(
            cx,
            "CREATE TABLE phase16_delim (id INT PRIMARY KEY, a INT) ENGINE=InnoDB",
        );
        let q = console(cx, &c);
        // The trigger body has `;` of its own: only the client `DELIMITER` keeps it in one piece.
        exec(
            cx,
            c.window,
            &q,
            "DELIMITER $$\nCREATE TRIGGER phase16_delim_bi BEFORE INSERT ON phase16_delim\n\
             FOR EACH ROW BEGIN\n  IF NEW.a IS NULL THEN SET NEW.a = 7; END IF;\n  SET NEW.a = NEW.a + 1;\nEND$$\n\
             DELIMITER ;\nINSERT INTO phase16_delim (id) VALUES (1);",
        );
        let ran: Vec<String> = q.read_with(cx, |q, _| {
            q.messages.iter().map(|m| m.text.to_string()).collect()
        });
        assert!(
            ran.iter().any(|m| m.starts_with("[1] CREATE TRIGGER"))
                && ran.iter().any(|m| m.starts_with("[2] INSERT"))
                && !ran.iter().any(|m| m.contains("DELIMITER")),
            "{var}: two statements ran and the DELIMITER lines were not sent: {ran:?}"
        );
        exec(cx, c.window, &q, "SELECT a FROM phase16_delim WHERE id = 1");
        let a = q
            .read_with(cx, |q, cx| q.first_cell_for_test(cx))
            .unwrap_or_default();
        let log: Vec<String> = q.read_with(cx, |q, _| {
            q.messages
                .iter()
                .map(|m| format!("{}{}", if m.error { "ERROR " } else { "" }, m.text))
                .collect()
        });
        assert_eq!(
            a, "8",
            "{var}: the trigger was created, then fired for the insert: {log:?}"
        );
        ddl(cx, "DROP TABLE phase16_delim");
    }
}

#[gpui_kit::test]
fn an_idle_open_transaction_is_flagged_once(cx: &mut TestAppContext) {
    let var = SERVERS[0];
    let Some(c) = connect_main_window(cx, var) else {
        return;
    };
    let q = console(cx, &c);
    q.update(cx, |q, _| q.tx_mode = TxMode::Manual);
    exec(cx, c.window, &q, "select 1");
    assert!(!q.read_with(cx, |q, _| q.idle_warned_for_test()));
    q.update(cx, |q, _| q.backdate_tx_for_test(6 * 60));
    // The test clock is virtual: let the one-second tick fire.
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    cx.run_until_parked();
    assert!(
        q.read_with(cx, |q, _| q.idle_warned_for_test()),
        "warned once the limit passed"
    );
    // Ending the transaction resets the clock.
    cx.update_window(c.window, |_, w, cx| q.update(cx, |q, cx| q.rollback(w, cx)))
        .unwrap();
    finished(cx, &q);
    assert!(!q.read_with(cx, |q, _| q.idle_warned_for_test()));
    assert_eq!(tx(cx, &q).0, None);
}
