//! Phase 15k: Explain and the safe EXPLAIN ANALYZE in the console. On PostgreSQL and CockroachDB
//! when their test servers are set; tables `phase15_plan*`, dropped at the end.

use gpui_kit::{AppContext as _, Entity, TestAppContext};
use saveslot_pg::SessionHandle;

use crate::query_tab::{PlanMode, QueryTab};
use crate::query_ui_tests::{new_query, set_text};
use crate::table_dialog_ui_tests::run_sql;
use crate::ui_tests::{Connected, connect_main_window, wait_for};

fn sum(cx: &mut TestAppContext, s: &SessionHandle, table: &str) -> String {
    let rs = cx
        .foreground_executor()
        .block_on(s.query(
            &format!("SELECT coalesce(sum(v), 0)::text FROM {table}"),
            10,
        ))
        .expect("checksum query");
    rs.rows[0][0].as_str().unwrap_or("").to_owned()
}

fn explain(cx: &mut TestAppContext, c: &Connected, q: &Entity<QueryTab>, sql: &str, analyze: bool) {
    set_text(cx, c.window, q, sql, 0);
    cx.update_window(c.window, |_, w, cx| {
        q.update(cx, |q, cx| q.explain(analyze, w, cx))
    })
    .unwrap();
    wait_for(cx, "explain finished", |cx| {
        q.read_with(cx, |q, _| !q.is_explaining_for_test())
    });
    // The history holds the statement as explained.
    let history = cx.read(|cx| {
        cx.global::<crate::state::AppState>()
            .history
            .search("EXPLAIN", None, 20)
    });
    assert!(
        history
            .iter()
            .any(|h| h.sql.contains("EXPLAIN") && h.sql.contains(sql) && h.outcome == "ok"),
        "{history:?}"
    );
}

#[gpui_kit::test]
fn explain_analyze_of_a_write_leaves_the_data_alone_outside_and_inside_a_transaction(
    cx: &mut TestAppContext,
) {
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some(c) = connect_main_window(cx, var) else {
            eprintln!("SKIP: {var} not set");
            continue;
        };
        // A session of its own, as a query tab opens for its first run: the main one also reads
        // the catalog in the background, and on CockroachDB a read that must restart (`40001`)
        // aborts the transaction it is in.
        let (rt, profile, password) = c.conns.read_with(cx, |p, cx| {
            let (profile, password) = p.connection_params(&p.primary_database());
            let rt = cx.global::<crate::state::AppState>().runtime.clone();
            (rt, profile, password)
        });
        let session = cx
            .foreground_executor()
            .block_on(SessionHandle::connect(&rt, &profile, password))
            .expect("a session for the tab");
        let table = "phase15_plan_t";
        assert!(run_sql(
            cx,
            &session,
            &format!("DROP TABLE IF EXISTS {table}")
        ));
        assert!(run_sql(
            cx,
            &session,
            &format!("CREATE TABLE {table} (id INT PRIMARY KEY, v INT NOT NULL)")
        ));
        assert!(run_sql(
            cx,
            &session,
            &format!("INSERT INTO {table} VALUES (1, 10), (2, 20)")
        ));
        let q = new_query(cx, c.window, &c.ws, None);
        q.update(cx, |q, _| q.use_session_for_test(session.clone()));
        let update = format!("UPDATE {table} SET v = v + 1000 WHERE id = 1");

        // Outside a transaction: real numbers, data unchanged, plan marked as rolled back.
        explain(cx, &c, &q, &update, true);
        let (plan, wrapped) = q
            .read_with(cx, |q, _| q.plan_for_test().map(|(p, w)| (p.clone(), w)))
            .expect("a plan");
        assert!(wrapped, "{var}");
        assert!(plan.analyzed, "{var}");
        assert!(plan.root.is_some(), "{var}: {}", plan.raw);
        assert_eq!(sum(cx, &session, table), "30", "{var}");
        assert!(
            !session.tx_status().is_open(),
            "{var}: SaveSlot left a transaction open"
        );

        // Inside the user's transaction: their uncommitted change stays, uncommitted.
        assert!(run_sql(cx, &session, "BEGIN"));
        assert!(run_sql(
            cx,
            &session,
            &format!("UPDATE {table} SET v = v + 1 WHERE id = 2")
        ));
        explain(cx, &c, &q, &update, true);
        assert_eq!(sum(cx, &session, table), "31", "{var}");
        assert!(
            session.tx_status().is_open(),
            "{var}: the user's transaction must stay open"
        );
        assert!(run_sql(cx, &session, "ROLLBACK"));
        assert_eq!(
            sum(cx, &session, table),
            "30",
            "{var}: the user's change was never committed"
        );

        // Plain EXPLAIN is not wrapped and not analysed.
        explain(
            cx,
            &c,
            &q,
            &format!("SELECT * FROM {table} WHERE id = 1"),
            false,
        );
        let (plan, wrapped) = q
            .read_with(cx, |q, _| q.plan_for_test().map(|(p, w)| (p.clone(), w)))
            .expect("a plan");
        assert!(!wrapped && !plan.analyzed, "{var}");
        // The second explain of the same statement can be compared with the first, and every view
        // renders without panicking.
        explain(
            cx,
            &c,
            &q,
            &format!("SELECT * FROM {table} WHERE id = 1"),
            false,
        );
        assert!(
            q.read_with(cx, |q, _| q.has_previous_plan_for_test()),
            "{var}"
        );
        for mode in [
            PlanMode::Diagram,
            PlanMode::Flame,
            PlanMode::Compare,
            PlanMode::Tree,
        ] {
            q.update(cx, |q, cx| q.set_plan_mode_for_test(mode, cx));
            cx.run_until_parked();
        }
        assert!(run_sql(cx, &session, &format!("DROP TABLE {table}")));
    }
}

#[gpui_kit::test]
fn a_read_only_profile_refuses_explain_analyze_of_a_write_before_anything_runs(
    cx: &mut TestAppContext,
) {
    let mut profile = saveslot_core::ConnectionProfile::new("fake");
    profile.read_only = true;
    let (window, _ws, q) = crate::query_ui_tests::fake_main_window_with(cx, profile);
    set_text(cx, window, &q, "UPDATE t SET a = 1 WHERE id = 2", 0);
    cx.update_window(window, |_, w, cx| {
        q.update(cx, |q, cx| q.explain(true, w, cx))
    })
    .unwrap();
    assert!(q.read_with(cx, |q, _| q.plan_for_test().is_none()));
    assert!(q.read_with(cx, |q, _| {
        q.messages_for_test()
            .iter()
            .any(|m| m.contains("read-only"))
    }));
}

#[gpui_kit::test]
fn the_distsql_link_is_copied_on_cockroach_and_not_offered_on_postgres(cx: &mut TestAppContext) {
    if let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_CRDB_URL") {
        let q = new_query(cx, c.window, &c.ws, None);
        set_text(cx, c.window, &q, "SELECT 1", 0);
        cx.update_window(c.window, |_, w, cx| {
            q.update(cx, |q, cx| q.copy_distsql_link(w, cx))
        })
        .unwrap();
        wait_for(cx, "the link was copied", |cx| {
            cx.read_from_clipboard()
                .and_then(|i| i.text())
                .is_some_and(|t| t.starts_with("https://"))
        });
    }
    if let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") {
        let has = c.conns.read_with(cx, |p, _| {
            p.session
                .info()
                .capabilities
                .contains(saveslot_core::Capabilities::DISTSQL_PLAN)
        });
        assert!(!has);
    }
}

/// MySQL and MariaDB (16j): the console asks what a write's tables can undo before measuring it.
#[gpui_kit::test]
fn mysql_explain_analyze_measures_a_write_only_on_a_table_that_can_undo_it(
    cx: &mut TestAppContext,
) {
    for var in ["SAVESLOT_TEST_MYSQL_URL", "SAVESLOT_TEST_MARIADB_URL"] {
        let Some(c) = connect_main_window(cx, var) else {
            continue;
        };
        let session = c.conns.read_with(cx, |p, _| p.session.clone());
        for sql in [
            "DROP TABLE IF EXISTS phase16j_ui_t, phase16j_ui_m",
            "CREATE TABLE phase16j_ui_t (id INT PRIMARY KEY, v INT NOT NULL) ENGINE=InnoDB",
            "CREATE TABLE phase16j_ui_m (id INT PRIMARY KEY, v INT NOT NULL) ENGINE=MyISAM",
            "INSERT INTO phase16j_ui_t VALUES (1, 10)",
            "INSERT INTO phase16j_ui_m VALUES (1, 10)",
        ] {
            assert!(run_sql(cx, &session, sql), "{var}: {sql}");
        }
        let total = |cx: &mut TestAppContext, table: &str| {
            let rs = cx
                .foreground_executor()
                .block_on(session.query(&format!("SELECT SUM(v) FROM {table}"), 10))
                .expect("a sum");
            rs.rows[0][0].as_str().unwrap_or("").to_owned()
        };
        let q = new_query(cx, c.window, &c.ws, None);

        let update = "UPDATE phase16j_ui_t SET v = v + 1000 WHERE id = 1";
        // Not `explain` above: MariaDB's statement has no `EXPLAIN` in it to search for.
        set_text(cx, c.window, &q, update, 0);
        cx.update_window(c.window, |_, w, cx| {
            q.update(cx, |q, cx| q.explain(true, w, cx))
        })
        .unwrap();
        wait_for(cx, "explain finished", |cx| {
            q.read_with(cx, |q, _| !q.is_explaining_for_test())
        });
        let (plan, wrapped) = q
            .read_with(cx, |q, _| q.plan_for_test().map(|(p, w)| (p.clone(), w)))
            .expect("a plan");
        assert!(wrapped, "{var}");
        assert!(!plan.raw.is_empty(), "{var}");
        assert_eq!(total(cx, "phase16j_ui_t"), "10", "{var}");

        set_text(
            cx,
            c.window,
            &q,
            "UPDATE phase16j_ui_m SET v = v + 1000 WHERE id = 1",
            0,
        );
        cx.update_window(c.window, |_, w, cx| {
            q.update(cx, |q, cx| q.explain(true, w, cx))
        })
        .unwrap();
        wait_for(cx, "refused", |cx| {
            q.read_with(cx, |q, _| {
                q.messages_for_test().iter().any(|m| m.contains("InnoDB"))
            })
        });
        assert_eq!(total(cx, "phase16j_ui_m"), "10", "{var}: never run");

        assert!(run_sql(
            cx,
            &session,
            "DROP TABLE phase16j_ui_t, phase16j_ui_m"
        ));
    }
}
