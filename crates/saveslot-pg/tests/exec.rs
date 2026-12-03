//! Phase 4: single-statement execution on both servers (rows, commands, errors, notices,
//! truncation, cancel, transactions, timeout, read-only).

mod common;

use std::time::{Duration, Instant};

use saveslot_core::{ExecOptions, ExecResult, StatementOutcome, TlsMode, TxStatus};
use saveslot_pg::{DriverRuntime, SessionHandle};

struct Env {
    rt: std::sync::Arc<DriverRuntime>,
    s: SessionHandle,
}

fn env(url: &str) -> Env {
    let rt = std::sync::Arc::new(DriverRuntime::with_defaults().unwrap());
    let s = common::block_on(common::connect_url(&rt, url)).unwrap();
    Env { rt, s }
}

fn run(e: &Env, sql: &str) -> ExecResult {
    if std::env::var_os("TRACE").is_some() {
        eprintln!("run: {sql}");
    }
    common::block_on(e.s.execute(sql, ExecOptions::default())).unwrap()
}

fn run_with(e: &Env, sql: &str, opts: ExecOptions) -> ExecResult {
    common::block_on(e.s.execute(sql, opts)).unwrap()
}

fn rows(r: &ExecResult) -> &saveslot_core::ResultSet {
    match &r.outcome {
        StatementOutcome::Rows(rs) => rs,
        other => panic!("expected rows, got {other:?}"),
    }
}

fn error(r: &ExecResult) -> &saveslot_core::DbError {
    match &r.outcome {
        StatementOutcome::Error(e) => e,
        other => panic!("expected an error, got {other:?}"),
    }
}

fn tag(r: &ExecResult) -> &str {
    match &r.outcome {
        StatementOutcome::Command { tag, .. } => tag,
        other => panic!("expected a command, got {other:?}"),
    }
}

fn urls() -> Vec<(&'static str, String)> {
    [("pg", common::pg_url()), ("crdb", common::crdb_url())]
        .into_iter()
        .filter_map(|(n, u)| u.map(|u| (n, u)))
        .collect()
}

#[test]
fn rows_commands_and_tags() {
    for (name, url) in urls() {
        let e = env(&url);
        run(&e, "drop table if exists phase4_t");
        let r = run(&e, "select 1::int8 as a, 'x'::text as b, null::text as c");
        let rs = rows(&r);
        assert_eq!(rs.rows.len(), 1, "{name}");
        assert_eq!(
            rs.columns
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
        assert_eq!(rs.columns[0].type_name.as_deref(), Some("int8"));
        assert_eq!(rs.columns[1].type_name.as_deref(), Some("text"));
        assert!(rs.rows[0][2].as_str().is_none());
        assert!(!rs.truncated);
        assert_eq!(
            tag(&run(&e, "create table phase4_t (a int primary key, b int)")),
            "CREATE TABLE",
            "{name}"
        );
        assert_eq!(
            tag(&run(
                &e,
                "insert into phase4_t values (1, 1), (2, 2), (3, 3)"
            )),
            "INSERT 0 3"
        );
        assert_eq!(
            tag(&run(&e, "update phase4_t set b = b + 1 where a < 3")),
            "UPDATE 2"
        );
        assert_eq!(
            tag(&run(&e, "delete from phase4_t where a = 3")),
            "DELETE 1"
        );
        // A zero-row SELECT still has its columns.
        let r = run(&e, "select a, b from phase4_t where false");
        assert_eq!(rows(&r).columns.len(), 2);
        assert!(rows(&r).rows.is_empty());
        // SHOW goes through the plain path.
        assert!(!rows(&run(&e, "show server_version_num")).rows.is_empty() || name == "crdb");
        assert_eq!(tag(&run(&e, "drop table phase4_t")), "DROP TABLE");
        assert_eq!(run(&e, "select 1").tx, TxStatus::Idle);
    }
}

#[test]
fn errors_carry_sqlstate_and_a_character_position() {
    for (name, url) in urls() {
        let e = env(&url);
        let r = run(&e, "select 'é表😀' + from nowhere");
        let err = error(&r);
        assert_eq!(err.sqlstate, "42601", "{name}: {err:?}");
        let pos = err.position.expect("syntax errors have a position");
        // The position is in characters of the statement we sent (not offset by the cursor wrapper).
        let off =
            saveslot_core::sql::error_offset_in_document("select 'é表😀' + from nowhere", 0, pos);
        assert!(
            ["from", "+ from", "+"]
                .iter()
                .any(|w| "select 'é表😀' + from nowhere"[off..].starts_with(w)),
            "{name}: pos {pos}"
        );
        // A plain-path error too.
        let r = run(&e, "selec 1");
        assert_eq!(error(&r).position, Some(1));
        // Runtime error from inside the cursor FETCH.
        let r = run(&e, "select 1 / (g - 3) from generate_series(1, 5) g");
        assert_eq!(error(&r).sqlstate, "22012", "{name}");
        // The session still works.
        assert_eq!(rows(&run(&e, "select 1")).rows.len(), 1);
    }
}

#[test]
fn rows_are_bounded_without_buffering_everything() {
    for (name, url) in urls() {
        let e = env(&url);
        let t = Instant::now();
        let r = run_with(
            &e,
            "select generate_series(1, 10000000)",
            ExecOptions {
                max_rows: Some(1000),
                statement_timeout: None,
            },
        );
        let rs = rows(&r);
        assert_eq!(rs.rows.len(), 1000, "{name}");
        assert!(rs.truncated);
        assert!(
            t.elapsed() < Duration::from_secs(5),
            "{name}: {:?}",
            t.elapsed()
        );
        // Exactly max_rows rows is not "truncated".
        let r = run_with(
            &e,
            "select generate_series(1, 5)",
            ExecOptions {
                max_rows: Some(5),
                statement_timeout: None,
            },
        );
        assert!(!rows(&r).truncated && rows(&r).rows.len() == 5);
        // Fetch all.
        let r = run_with(
            &e,
            "select generate_series(1, 2500)",
            ExecOptions {
                max_rows: None,
                statement_timeout: None,
            },
        );
        assert_eq!(rows(&r).rows.len(), 2500);
    }
}

#[test]
fn notices_are_captured() {
    for (name, url) in urls() {
        let e = env(&url);
        let r = run(&e, "do $$ begin raise notice 'hello %', 42; end $$");
        if matches!(r.outcome, StatementOutcome::Error(_)) && name == "crdb" {
            eprintln!("SKIP: this CockroachDB does not support DO blocks");
            continue;
        }
        assert!(
            r.notices
                .iter()
                .any(|n| n.message == "hello 42" && n.severity == "NOTICE"),
            "{name}: {:?}",
            r.notices
        );
        // Notices do not leak into the next statement.
        let again = run(&e, "select 1");
        assert!(again.notices.is_empty(), "{name}: {:?}", again.notices);
    }
}

#[test]
fn cancel_stops_a_long_query_and_the_session_survives() {
    for (name, url) in urls() {
        let e = env(&url);
        let s2 = e.s.clone();
        let started = Instant::now();
        let h = std::thread::spawn(move || {
            common::block_on(s2.execute("select pg_sleep(60)", ExecOptions::default())).unwrap()
        });
        std::thread::sleep(Duration::from_millis(300));
        common::block_on(e.s.cancel_until_idle(&e.rt, Duration::from_secs(10))).unwrap();
        let r = h.join().unwrap();
        assert!(
            r.is_cancelled() || name == "crdb",
            "{name}: {:?}",
            r.outcome
        ); // CRDB may end pg_sleep early instead of erroring
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{name}: cancel took {:?}",
            started.elapsed()
        );
        assert_eq!(rows(&run(&e, "select 1")).rows.len(), 1);
        assert_eq!(e.s.tx_status(), TxStatus::Idle);
    }
}

#[test]
fn statement_timeout_cancels_server_side() {
    for (name, url) in urls() {
        let e = env(&url);
        let t = Instant::now();
        let r = run_with(
            &e,
            "select pg_sleep(30)",
            ExecOptions {
                max_rows: Some(10),
                statement_timeout: Some(Duration::from_millis(400)),
            },
        );
        assert!(
            error(&r).message.contains("statement timeout"),
            "{name}: {:?}",
            r.outcome
        );
        assert!(t.elapsed() < Duration::from_secs(5));
        assert_eq!(rows(&run(&e, "select 1")).rows.len(), 1);
    }
}

#[test]
fn transaction_status_transitions_and_rollback_is_real() {
    for (name, url) in urls() {
        let e = env(&url);
        let other = env(&url);
        run(&e, "drop table if exists phase4_tx");
        run(&e, "create table phase4_tx (a int primary key)");

        assert_eq!(run(&e, "begin").tx, TxStatus::InTransaction, "{name}");
        assert_eq!(
            run(&e, "insert into phase4_tx values (1)").tx,
            TxStatus::InTransaction
        );
        // SELECTs inside a transaction use a savepoint, not a nested BEGIN, and keep the state.
        let r = run(&e, "select count(*) from phase4_tx");
        assert_eq!(rows(&r).rows[0][0].as_str(), Some("1"));
        assert_eq!(r.tx, TxStatus::InTransaction);
        assert_eq!(e.s.tx_status(), TxStatus::InTransaction);
        // Not visible from another session until commit. (A CockroachDB reader would block on the
        // writer's uncommitted intent, so only PostgreSQL is checked here.)
        if name == "pg" {
            assert_eq!(
                rows(&run(&other, "select count(*) from phase4_tx")).rows[0][0].as_str(),
                Some("0")
            );
        }

        // An error aborts the transaction.
        let r = run(&e, "insert into phase4_tx values (1)");
        assert_eq!(error(&r).sqlstate, "23505");
        assert_eq!(r.tx, TxStatus::Failed, "{name}");
        let r = run(&e, "select 1");
        assert_eq!(
            error(&r).sqlstate,
            "25P02",
            "{name}: statements are refused until rollback"
        );
        assert_eq!(r.tx, TxStatus::Failed);

        assert_eq!(run(&e, "rollback").tx, TxStatus::Idle);
        assert_eq!(
            rows(&run(&other, "select count(*) from phase4_tx")).rows[0][0].as_str(),
            Some("0"),
            "rollback really rolled back"
        );

        // Commit path.
        run(&e, "begin");
        run(&e, "insert into phase4_tx values (7)");
        assert_eq!(run(&e, "commit").tx, TxStatus::Idle);
        assert_eq!(
            rows(&run(&other, "select count(*) from phase4_tx")).rows[0][0].as_str(),
            Some("1")
        );
        run(&e, "drop table phase4_tx");
    }
}

#[test]
fn data_modifying_with_falls_back_to_a_plain_run_exactly_once() {
    for (name, url) in urls() {
        let e = env(&url);
        run(&e, "drop table if exists phase4_cte");
        run(&e, "create table phase4_cte (a int)");
        let r = run(
            &e,
            "with x as (insert into phase4_cte values (1) returning a) select * from x",
        );
        assert_eq!(rows(&r).rows.len(), 1, "{name}: {:?}", r.outcome);
        assert_eq!(
            rows(&run(&e, "select count(*) from phase4_cte")).rows[0][0].as_str(),
            Some("1"),
            "{name}: the CTE ran exactly once"
        );
        assert_eq!(e.s.tx_status(), TxStatus::Idle);
        run(&e, "drop table phase4_cte");
    }
}

#[test]
fn unsupported_statements_are_refused_cleanly() {
    for (_, url) in urls() {
        let e = env(&url);
        let r = run(&e, "copy phase4_nothing from stdin");
        assert_eq!(error(&r).sqlstate, "0A000");
        assert!(error(&r).message.contains("COPY"));
        assert_eq!(error(&run(&e, "listen foo")).sqlstate, "0A000");
        assert_eq!(rows(&run(&e, "select 1")).rows.len(), 1);
    }
}

#[test]
fn read_only_profiles_reject_writes_cleanly() {
    for (name, url) in urls() {
        let rt = DriverRuntime::with_defaults().unwrap();
        let (mut p, pw) = common::profile(&url);
        p.read_only = true;
        p.tls.mode = TlsMode::Prefer;
        let s = common::block_on(saveslot_pg::SessionHandle::connect(&rt, &p, pw)).unwrap();
        let r =
            common::block_on(s.execute("create table phase4_ro (a int)", ExecOptions::default()))
                .unwrap();
        assert_eq!(error(&r).sqlstate, "25006", "{name}: {:?}", r.outcome);
        assert_eq!(r.tx, TxStatus::Idle);
        let r = common::block_on(s.execute("select 1", ExecOptions::default())).unwrap();
        assert_eq!(rows(&r).rows.len(), 1);
    }
}
