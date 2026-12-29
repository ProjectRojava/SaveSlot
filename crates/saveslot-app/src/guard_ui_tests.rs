//! Guard-rail tests (ADR-026) on the fake session: what runs, what waits for an answer, what is
//! refused, and that a dry run leaves nothing open. They drive the query tab's methods; the
//! dialog's buttons only forward to them.

use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};
use saveslot_core::{ConnectionProfile, EnvTag, TxMode};

use crate::query_tab::{QueryEvent, QueryTab, RunScope};
use crate::query_ui_tests::{fake_main_window_with, finished, run, set_text};
use crate::state::AppState;

fn main_window(
    cx: &mut TestAppContext,
    tag: EnvTag,
    read_only: bool,
) -> (AnyWindowHandle, Entity<QueryTab>) {
    let mut profile = ConnectionProfile::new("guarded");
    profile.color = tag;
    profile.read_only = read_only;
    let (window, _ws, q) = fake_main_window_with(cx, profile);
    (window, q)
}

fn titles(cx: &mut TestAppContext, q: &Entity<QueryTab>) -> Vec<String> {
    q.read_with(cx, |q, _| {
        q.results.iter().map(|r| r.title.to_string()).collect()
    })
}

fn messages(cx: &mut TestAppContext, q: &Entity<QueryTab>) -> Vec<String> {
    q.read_with(cx, |q, _| {
        q.messages.iter().map(|m| m.text.to_string()).collect()
    })
}

fn confirm(cx: &mut TestAppContext, window: AnyWindowHandle, q: &Entity<QueryTab>, dry: bool) {
    cx.update_window(window, |_, w, cx| {
        q.update(cx, |q, cx| q.confirm_guarded_run(dry, w, cx))
    })
    .unwrap();
}

#[gpui_kit::test]
fn production_asks_before_an_unbounded_delete_and_not_before_a_bounded_one(
    cx: &mut TestAppContext,
) {
    let (window, q) = main_window(cx, EnvTag::Prod, false);
    set_text(cx, window, &q, "delete from t where id = 1", 0);
    run(cx, window, &q, RunScope::All);
    finished(cx, &q);
    assert_eq!(
        titles(cx, &q),
        ["Result 1 (DELETE 1)"],
        "a bounded delete runs"
    );
    assert!(q.read_with(cx, |q, _| q.pending_guard().is_none()));

    let before_messages = q.read_with(cx, |q, _| q.messages.len());
    set_text(cx, window, &q, "delete from t", 0);
    run(cx, window, &q, RunScope::All);
    // Held back: nothing ran, the question is pending and names the statement.
    assert!(!q.read_with(cx, |q, _| q.is_running()));
    let pending = q.read_with(cx, |q, _| {
        q.pending_guard()
            .map(|p| (p.findings.clone(), p.can_dry_run))
    });
    let (findings, can_dry_run) = pending.expect("a question is pending");
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].sql, "delete from t");
    assert_eq!(findings[0].class, saveslot_core::GuardClass::WriteUnbounded);
    // Smart mode opened a transaction for the bounded delete above: a dry run would nest in it.
    assert!(!can_dry_run);
    assert_eq!(
        titles(cx, &q),
        ["Result 1 (DELETE 1)"],
        "only the earlier, bounded run's result is there"
    );
    assert_eq!(
        q.read_with(cx, |q, _| q.messages.len()),
        before_messages,
        "nothing new was logged: nothing was sent"
    );

    confirm(cx, window, &q, false);
    finished(cx, &q);
    assert_eq!(titles(cx, &q), ["Result 1 (DELETE 1)"]);
    assert!(q.read_with(cx, |q, _| q.pending_guard().is_none()));
}

#[gpui_kit::test]
fn cancelling_the_question_runs_nothing(cx: &mut TestAppContext) {
    let (window, q) = main_window(cx, EnvTag::Prod, false);
    set_text(cx, window, &q, "select 1; truncate t; drop table t", 0);
    run(cx, window, &q, RunScope::All);
    let numbers = q.read_with(cx, |q, _| {
        q.pending_guard()
            .map(|p| p.findings.iter().map(|f| f.number).collect::<Vec<_>>())
    });
    assert_eq!(
        numbers,
        Some(vec![2, 3]),
        "the whole script is classified up front"
    );
    q.update(cx, |q, cx| q.cancel_guarded_run(cx));
    assert!(q.read_with(cx, |q, _| q.pending_guard().is_none()));
    // Confirming after a cancel does nothing.
    confirm(cx, window, &q, false);
    assert!(titles(cx, &q).is_empty());
}

#[gpui_kit::test]
fn other_environments_run_everything_by_default(cx: &mut TestAppContext) {
    for tag in [EnvTag::None, EnvTag::Dev, EnvTag::Staging] {
        let (window, q) = main_window(cx, tag, false);
        set_text(cx, window, &q, "delete from t; drop table t", 0);
        run(cx, window, &q, RunScope::All);
        finished(cx, &q);
        assert_eq!(titles(cx, &q).len(), 2, "{tag:?}");
    }
}

#[gpui_kit::test]
fn rules_in_settings_can_block_or_relax(cx: &mut TestAppContext) {
    let (window, q) = main_window(cx, EnvTag::Dev, false);
    cx.update(|cx| {
        let guard = &mut cx.global_mut::<AppState>().settings.user.guard;
        guard.insert("dev-ddl".into(), "block".into());
    });
    set_text(cx, window, &q, "create table t (a int)", 0);
    run(cx, window, &q, RunScope::All);
    assert!(titles(cx, &q).is_empty());
    let msgs = messages(cx, &q);
    assert!(
        msgs.iter()
            .any(|m| m.contains("dev-ddl") && m.contains("changes the schema")),
        "{msgs:?}"
    );

    let (window, q) = main_window(cx, EnvTag::Prod, false);
    cx.update(|cx| {
        let guard = &mut cx.global_mut::<AppState>().settings.user.guard;
        guard.clear();
        guard.insert("prod-write-unbounded".into(), "allow".into());
    });
    set_text(cx, window, &q, "delete from t", 0);
    run(cx, window, &q, RunScope::All);
    finished(cx, &q);
    assert_eq!(titles(cx, &q).len(), 1);
    cx.update(|cx| cx.global_mut::<AppState>().settings.user.guard.clear());
}

#[gpui_kit::test]
fn a_read_only_connection_refuses_writes_before_anything_is_sent(cx: &mut TestAppContext) {
    let (window, q) = main_window(cx, EnvTag::None, true);
    set_text(cx, window, &q, "select 1; delete from t where id = 1", 0);
    run(cx, window, &q, RunScope::All);
    // Not even the leading select ran: the script is refused as a whole.
    assert!(titles(cx, &q).is_empty());
    let msgs = messages(cx, &q);
    assert!(
        msgs.iter()
            .any(|m| m.starts_with("Statement 2: This connection is read-only")),
        "{msgs:?}"
    );
    assert!(q.read_with(cx, |q, _| q.pending_guard().is_none()));

    for sql in [
        "set default_transaction_read_only = off",
        "begin read write",
        "drop table t",
        "frobnicate",
    ] {
        set_text(cx, window, &q, sql, 0);
        run(cx, window, &q, RunScope::All);
        assert!(titles(cx, &q).is_empty(), "{sql}");
    }
    for sql in [
        "select 1",
        "set search_path = a",
        "show all",
        "begin",
        "rollback",
    ] {
        set_text(cx, window, &q, sql, 0);
        run(cx, window, &q, RunScope::All);
        finished(cx, &q);
        assert_eq!(titles(cx, &q).len(), 1, "{sql}");
    }
}

#[gpui_kit::test]
fn a_dry_run_executes_inside_a_transaction_that_is_rolled_back(cx: &mut TestAppContext) {
    let (window, q) = main_window(cx, EnvTag::Prod, false);
    set_text(cx, window, &q, "delete from t", 0);
    // The dry run needs no confirmation: it cannot change anything.
    cx.update_window(window, |_, w, cx| {
        q.update(cx, |q, cx| q.dry_run(RunScope::All, w, cx))
    })
    .unwrap();
    finished(cx, &q);
    // The result must not read like a delete that happened.
    assert_eq!(titles(cx, &q), ["Result 1 (DELETE 1, rolled back)"]);
    let drawn = cx
        .update_window(window, |_, w, cx| {
            gpui_kit::test::TestWindowExt::render_frame(w, cx);
            gpui_kit::base::test_support::texts(w)
                .iter()
                .map(|t| t.text().to_owned())
                .collect::<Vec<_>>()
        })
        .unwrap();
    assert!(
        drawn
            .iter()
            .any(|t| t.starts_with("Rolled back: nothing was changed. 1 row(s) would be affected")),
        "{drawn:?}"
    );
    let msgs = messages(cx, &q);
    assert!(
        msgs.iter()
            .any(|m| m.contains("DELETE 1 (dry run: rolled back)")),
        "{msgs:?}"
    );
    assert!(
        msgs.iter()
            .any(|m| m.contains("rolled back, nothing was changed")),
        "{msgs:?}"
    );
    assert!(
        !q.read_with(cx, |q, _| q.tx_open()),
        "no transaction is left open"
    );
}

#[gpui_kit::test]
fn a_dry_run_is_rolled_back_even_when_a_statement_fails(cx: &mut TestAppContext) {
    let (window, q) = main_window(cx, EnvTag::None, false);
    set_text(
        cx,
        window,
        &q,
        "delete from t; select error; delete from u",
        0,
    );
    cx.update_window(window, |_, w, cx| {
        q.update(cx, |q, cx| q.dry_run(RunScope::All, w, cx))
    })
    .unwrap();
    finished(cx, &q);
    assert_eq!(
        titles(cx, &q),
        ["Result 1 (DELETE 1, rolled back)", "Error"]
    );
    assert!(!q.read_with(cx, |q, _| q.tx_open()));
    assert!(messages(cx, &q).iter().any(|m| m.contains("rolled back")));
}

#[gpui_kit::test]
fn a_dry_run_refuses_transaction_control_and_an_open_transaction(cx: &mut TestAppContext) {
    let (window, q) = main_window(cx, EnvTag::None, false);
    set_text(cx, window, &q, "delete from t; commit", 0);
    cx.update_window(window, |_, w, cx| {
        q.update(cx, |q, cx| q.dry_run(RunScope::All, w, cx))
    })
    .unwrap();
    assert!(titles(cx, &q).is_empty());
    assert!(
        messages(cx, &q)
            .iter()
            .any(|m| m.contains("cannot contain BEGIN"))
    );

    // With a transaction already open the dry run would nest inside the user's work.
    set_text(cx, window, &q, "begin", 0);
    run(cx, window, &q, RunScope::All);
    finished(cx, &q);
    set_text(cx, window, &q, "delete from t", 0);
    cx.update_window(window, |_, w, cx| {
        q.update(cx, |q, cx| q.dry_run(RunScope::All, w, cx))
    })
    .unwrap();
    assert!(
        messages(cx, &q)
            .iter()
            .any(|m| m.contains("without an open transaction"))
    );
    assert!(
        q.read_with(cx, |q, _| q.tx_open()),
        "the user's transaction is untouched"
    );
}

#[gpui_kit::test]
fn ddl_reports_the_schemas_it_touched(cx: &mut TestAppContext) {
    let (window, q) = main_window(cx, EnvTag::None, false);
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = events.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&q, move |_, ev: &QueryEvent, _| {
            if let QueryEvent::DdlExecuted { schemas, .. } = ev {
                sink.borrow_mut().push(schemas.clone());
            }
        })
    });
    set_text(
        cx,
        window,
        &q,
        "create table sales.t (a int); drop table t; create schema s; set search_path = x; create table u (a int)",
        0,
    );
    run(cx, window, &q, RunScope::All);
    finished(cx, &q);
    assert_eq!(
        *events.borrow(),
        [
            Some(vec!["sales".to_owned()]),
            Some(vec!["public".to_owned()]),
            None,
            None,
        ],
        "unqualified names fall back to the whole database once search_path changed"
    );
}

/// The same flow on a real session: a staging connection that asks before touching every row.
fn guard_flow(cx: &mut TestAppContext, c: crate::ui_tests::Connected, table: &str, label: &str) {
    use crate::query_ui_tests::new_query;
    let q = new_query(cx, c.window, &c.ws, None);
    let count = |cx: &mut TestAppContext, q: &Entity<QueryTab>| {
        set_text(cx, c.window, q, &format!("select count(*) from {table}"), 0);
        run(cx, c.window, q, RunScope::All);
        finished(cx, q);
        q.read_with(cx, |q, cx| q.first_cell_for_test(cx))
            .unwrap_or_default()
    };
    set_text(
        cx,
        c.window,
        &q,
        &format!(
            "drop table if exists {table}; create table {table} (id integer primary key, v text); insert into {table} values (1, 'a'), (2, 'b'), (3, 'c')"
        ),
        0,
    );
    run(cx, c.window, &q, RunScope::All);
    // The DROP in the setup asks too.
    confirm(cx, c.window, &q, false);
    finished(cx, &q);
    assert_eq!(count(cx, &q), "3", "{label}");

    // A delete without WHERE waits for an answer; cancelling leaves the rows alone.
    set_text(cx, c.window, &q, &format!("delete from {table}"), 0);
    run(cx, c.window, &q, RunScope::All);
    assert!(
        q.read_with(cx, |q, _| q.pending_guard().is_some()),
        "{label}"
    );
    q.update(cx, |q, cx| q.cancel_guarded_run(cx));
    assert_eq!(count(cx, &q), "3", "{label}");

    // A dry run reports the row count and changes nothing.
    set_text(cx, c.window, &q, &format!("delete from {table}"), 0);
    cx.update_window(c.window, |_, w, cx| {
        q.update(cx, |q, cx| q.dry_run(RunScope::All, w, cx))
    })
    .unwrap();
    finished(cx, &q);
    assert_eq!(
        titles(cx, &q),
        ["Result 1 (DELETE 3, rolled back)"],
        "{label}"
    );
    assert!(!q.read_with(cx, |q, _| q.tx_open()), "{label}");
    assert_eq!(count(cx, &q), "3", "{label}: the dry run was rolled back");

    // A bounded delete runs without a question; confirming the unbounded one removes the rest.
    set_text(
        cx,
        c.window,
        &q,
        &format!("delete from {table} where id = 1"),
        0,
    );
    run(cx, c.window, &q, RunScope::All);
    finished(cx, &q);
    assert!(
        q.read_with(cx, |q, _| q.pending_guard().is_none()),
        "{label}"
    );
    assert_eq!(count(cx, &q), "2", "{label}");
    set_text(cx, c.window, &q, &format!("delete from {table}"), 0);
    run(cx, c.window, &q, RunScope::All);
    confirm(cx, c.window, &q, false);
    finished(cx, &q);
    assert_eq!(count(cx, &q), "0", "{label}");

    set_text(cx, c.window, &q, &format!("drop table {table}"), 0);
    run(cx, c.window, &q, RunScope::All);
    confirm(cx, c.window, &q, false);
    finished(cx, &q);
}

fn ask_on_staging(s: &mut saveslot_store::UserSettings) {
    s.guard
        .insert("staging-write-unbounded".into(), "confirm".into());
    s.guard.insert("staging-drop".into(), "confirm".into());
}

#[gpui_kit::test]
fn the_guard_rails_work_on_a_real_sqlite_file(cx: &mut TestAppContext) {
    use saveslot_core::{SqliteOpenMode, SqliteSettings};
    let dir = tempfile::tempdir().unwrap();
    let mut profile = ConnectionProfile::sqlite(
        "guard",
        SqliteSettings {
            path: dir.path().join("phase11f.sqlite"),
            open_mode: SqliteOpenMode::Create,
            journal_mode: Default::default(),
            foreign_keys: true,
        },
    );
    profile.color = EnvTag::Staging;
    let c = crate::ui_tests::connect_profile(cx, profile, None, ask_on_staging);
    guard_flow(cx, c, "phase11f_sqlite", "sqlite");
}

#[gpui_kit::test]
fn the_guard_rails_work_on_postgres_and_cockroachdb(cx: &mut TestAppContext) {
    for (var, table) in [
        ("SAVESLOT_TEST_PG_URL", "phase11f_pg"),
        ("SAVESLOT_TEST_CRDB_URL", "phase11f_crdb"),
    ] {
        let Some((mut profile, pw)) = crate::ui_tests::profile_from(var) else {
            continue;
        };
        profile.color = EnvTag::Staging;
        let c = crate::ui_tests::connect_profile(cx, profile, pw, ask_on_staging);
        guard_flow(cx, c, table, var);
    }
}

const IMPLICIT_COMMIT_SERVERS: [(&str, bool); 4] = [
    ("SAVESLOT_TEST_MYSQL_URL", true),
    ("SAVESLOT_TEST_MARIADB_URL", true),
    ("SAVESLOT_TEST_PG_URL", false),
    ("SAVESLOT_TEST_CRDB_URL", false),
];

fn exec(cx: &mut TestAppContext, w: AnyWindowHandle, q: &Entity<QueryTab>, sql: &str) {
    set_text(cx, w, q, sql, 0);
    run(cx, w, q, RunScope::All);
    finished(cx, q);
}

fn open_tx(cx: &mut TestAppContext, q: &Entity<QueryTab>) -> bool {
    q.read_with(cx, |q, _| q.tx_summary_for_test().0.is_some())
}

#[gpui_kit::test]
fn the_implicit_commit_warning_appears_in_manual_mode_with_an_open_transaction_and_not_in_autocommit(
    cx: &mut TestAppContext,
) {
    for (var, commits_by_itself) in IMPLICIT_COMMIT_SERVERS {
        let Some(c) = crate::ui_tests::connect_main_window(cx, var) else {
            continue;
        };
        let session = c.conns.read_with(cx, |p, _| p.session.clone());
        let ddl = |cx: &mut TestAppContext, sql: &str| {
            assert!(
                crate::table_dialog_ui_tests::run_sql(cx, &session, sql),
                "{var}: {sql}"
            );
        };
        ddl(cx, "DROP TABLE IF EXISTS phase16_implicit");
        ddl(cx, "CREATE TABLE phase16_implicit (id INT PRIMARY KEY)");

        // Manual mode, a write has opened the transaction.
        let q = crate::query_ui_tests::new_query(cx, c.window, &c.ws, None);
        q.update(cx, |q, _| q.tx_mode = TxMode::Manual);
        exec(cx, c.window, &q, "INSERT INTO phase16_implicit VALUES (1)");
        assert!(open_tx(cx, &q), "{var}: the write opened a transaction");

        set_text(
            cx,
            c.window,
            &q,
            "ALTER TABLE phase16_implicit ADD COLUMN n INT",
            0,
        );
        run(cx, c.window, &q, RunScope::All);
        if commits_by_itself {
            let held = q.read_with(cx, |q, _| q.pending_guard().map(|p| p.findings.clone()));
            let findings = held.expect("the statement is held back and the user is asked");
            assert_eq!(findings.len(), 1, "{var}");
            assert_eq!(findings[0].number, 1, "{var}");
            assert!(
                findings[0].commits_open_transaction && !findings[0].by_rule,
                "{var}"
            );
            assert_eq!(
                findings[0].describe(),
                "commits the open transaction",
                "{var}"
            );
            assert!(
                !q.read_with(cx, |q, _| q.is_running()),
                "{var}: nothing was sent"
            );
            // Cancel: the transaction is still there with its row.
            q.update(cx, |q, cx| q.cancel_guarded_run(cx));
            assert!(open_tx(cx, &q), "{var}");
            // Run: the statement commits what was pending.
            run(cx, c.window, &q, RunScope::All);
            confirm(cx, c.window, &q, false);
            finished(cx, &q);
            assert!(!open_tx(cx, &q), "{var}: the server ended the transaction");
        } else {
            // Transactional DDL: nothing to warn about, the statement just runs.
            assert!(
                q.read_with(cx, |q, _| q.pending_guard().is_none()),
                "{var}: DDL rolls back with its transaction here"
            );
            finished(cx, &q);
            cx.update_window(c.window, |_, w, cx| q.update(cx, |q, cx| q.rollback(w, cx)))
                .unwrap();
            finished(cx, &q);
        }

        // Auto-commit never asks, whatever the engine.
        let auto = crate::query_ui_tests::new_query(cx, c.window, &c.ws, None);
        auto.update(cx, |q, _| q.tx_mode = TxMode::Auto);
        exec(
            cx,
            c.window,
            &auto,
            "INSERT INTO phase16_implicit VALUES (2)",
        );
        set_text(
            cx,
            c.window,
            &auto,
            "ALTER TABLE phase16_implicit ADD COLUMN m INT",
            0,
        );
        run(cx, c.window, &auto, RunScope::All);
        assert!(
            auto.read_with(cx, |q, _| q.pending_guard().is_none()),
            "{var}: autocommit has no transaction to commit"
        );
        finished(cx, &auto);

        // A dry run of a statement that commits by itself is refused where the server would
        // apply it for real.
        if commits_by_itself {
            let dry = crate::query_ui_tests::new_query(cx, c.window, &c.ws, None);
            set_text(
                cx,
                c.window,
                &dry,
                "ALTER TABLE phase16_implicit ADD COLUMN k INT",
                0,
            );
            cx.update_window(c.window, |_, w, cx| {
                dry.update(cx, |q, cx| q.dry_run(RunScope::All, w, cx))
            })
            .unwrap();
            assert!(
                !dry.read_with(cx, |q, _| q.is_running()),
                "{var}: refused, not run"
            );
            cx.run_until_parked();
            assert!(
                messages(cx, &dry)
                    .iter()
                    .any(|m| m.contains("applied for real")),
                "{var}: the refusal says why"
            );
        }
        ddl(cx, "DROP TABLE IF EXISTS phase16_implicit");
    }
}

#[gpui_kit::test]
fn rows_from_a_dry_run_say_they_were_rolled_back(cx: &mut TestAppContext) {
    let (window, q) = main_window(cx, EnvTag::None, false);
    set_text(cx, window, &q, "select 1", 0);
    cx.update_window(window, |_, w, cx| {
        q.update(cx, |q, cx| q.dry_run(RunScope::All, w, cx))
    })
    .unwrap();
    finished(cx, &q);
    assert_eq!(titles(cx, &q), ["Result 1 (1 row, rolled back)"]);
}
