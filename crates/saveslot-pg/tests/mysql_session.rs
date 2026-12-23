//! Phase 16b: a MySQL or MariaDB profile through the same `SessionHandle` as every other engine:
//! statements, bound values, streaming, cancel.

mod common;

use std::time::{Duration, Instant};

use saveslot_core::{
    Binds, Cell, CoreError, ExecOptions, SessionOptions, StatementOutcome, StreamEvent,
};
use saveslot_pg::{DriverRuntime, SessionHandle, SessionState};

/// Tests that count the server's `KILL`s must not run beside tests that issue them.
static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn kill_count(s: &SessionHandle) -> u64 {
    let rs = common::block_on(s.query("SHOW GLOBAL STATUS LIKE 'Com_kill'", 1)).unwrap();
    text(&rs.rows[0][1])
        .and_then(|v| v.parse().ok())
        .expect("a number")
}

fn servers() -> Vec<(&'static str, String)> {
    [
        ("mysql", common::mysql_url()),
        ("mariadb", common::mariadb_url()),
    ]
    .into_iter()
    .filter_map(|(n, u)| u.map(|u| (n, u)))
    .collect()
}

fn connect(url: &str) -> (DriverRuntime, SessionHandle) {
    let rt = DriverRuntime::with_defaults().unwrap();
    let s = common::block_on(common::connect_url(&rt, url)).unwrap();
    (rt, s)
}

fn exec(s: &SessionHandle, sql: &str) -> saveslot_core::ExecResult {
    common::block_on(s.execute(sql, ExecOptions::default())).unwrap()
}

fn run_ok(s: &SessionHandle, sql: &str) {
    let r = exec(s, sql);
    assert!(
        !matches!(r.outcome, StatementOutcome::Error(_)),
        "{sql}: {:?}",
        r.outcome
    );
}

fn text(c: &Cell) -> Option<&str> {
    match c {
        Cell::Null => None,
        Cell::Text(t) => Some(t),
    }
}

#[test]
fn mysql_session_runs_exec_and_params() {
    let _one = one_at_a_time();
    for (name, url) in servers() {
        let (_rt, s) = connect(&url);
        assert!(s.info().mysql.is_some(), "{name}: the flavour is known");

        run_ok(&s, "DROP TABLE IF EXISTS phase16_session_exec");
        run_ok(
            &s,
            "CREATE TABLE phase16_session_exec (id INT AUTO_INCREMENT PRIMARY KEY, label VARCHAR(20))",
        );

        // A write reports its tag and affected rows.
        let r = exec(
            &s,
            "INSERT INTO phase16_session_exec (label) VALUES ('a'), ('b'), ('c')",
        );
        match &r.outcome {
            StatementOutcome::Command { tag, rows_affected } => {
                assert_eq!((*rows_affected, tag.as_str()), (3, "INSERT 0 3"), "{name}");
            }
            other => panic!("{name}: {other:?}"),
        }

        // A read returns text cells, the column's origin and a type name.
        let r = exec(&s, "SELECT id, label FROM phase16_session_exec ORDER BY id");
        let StatementOutcome::Rows(rs) = &r.outcome else {
            panic!("{name}: {:?}", r.outcome)
        };
        assert_eq!(rs.rows.len(), 3, "{name}");
        assert_eq!(text(&rs.rows[1][1]), Some("b"), "{name}");
        assert_eq!(rs.columns[0].type_name.as_deref(), Some("int"), "{name}");
        assert_eq!(
            rs.columns[1].origin,
            Some(saveslot_core::ColumnOrigin::Named {
                schema: "saveslot".into(),
                table: "phase16_session_exec".into(),
                column: "label".into(),
            }),
            "{name}"
        );

        // The row limit truncates and says so.
        let r = common::block_on(s.execute(
            "SELECT id FROM phase16_session_exec",
            ExecOptions {
                max_rows: Some(2),
                ..Default::default()
            },
        ))
        .unwrap();
        let StatementOutcome::Rows(rs) = &r.outcome else {
            panic!("{name}")
        };
        assert_eq!((rs.rows.len(), rs.truncated), (2, true), "{name}");

        // Bound values (`$n` markers) reach the server as values, never as SQL text.
        let r = common::block_on(s.execute_bound(
            "SELECT label FROM phase16_session_exec WHERE label = $1 OR label = $2 ORDER BY label",
            Binds {
                values: vec![Some("c".into()), Some("a' OR '1'='1".into())],
                ..Default::default()
            },
            ExecOptions::default(),
        ))
        .unwrap();
        let StatementOutcome::Rows(rs) = &r.outcome else {
            panic!("{name}: {:?}", r.outcome)
        };
        assert_eq!(rs.rows.len(), 1, "{name}: the quote is data");
        assert_eq!(text(&rs.rows[0][0]), Some("c"), "{name}");

        // `query_params` binds the same way.
        let rs = common::block_on(s.query_params(
            "SELECT CAST(id AS CHAR) FROM phase16_session_exec WHERE label = $1",
            vec!["b".into()],
        ))
        .unwrap();
        assert_eq!(text(&rs.rows[0][0]), Some("2"), "{name}");

        // A syntax error is an error outcome with its place, and the session stays usable.
        let r = exec(&s, "SELEC 1");
        let StatementOutcome::Error(e) = &r.outcome else {
            panic!("{name}: {:?}", r.outcome)
        };
        assert_eq!(e.sqlstate, "42000", "{name}");
        assert_eq!(e.position, Some(1), "{name}");
        run_ok(&s, "SELECT 1");

        // `query` is the plain bounded read.
        let rs = common::block_on(s.query("SELECT 1 AS one UNION ALL SELECT 2", 1)).unwrap();
        assert_eq!((rs.rows.len(), rs.truncated), (1, true), "{name}");

        // Ping answers.
        common::block_on(s.ping()).unwrap();

        run_ok(&s, "DROP TABLE phase16_session_exec");
    }
}

#[test]
fn mysql_session_streams_batches() {
    let _one = one_at_a_time();
    for (name, url) in servers() {
        let (_rt, s) = connect(&url);
        let mut st = common::block_on(s.stream(
            "SELECT seq FROM (SELECT 1 AS seq UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL SELECT 4 UNION ALL SELECT 5) t ORDER BY seq",
            vec![],
            2,
            false,
        ))
        .unwrap();
        let (mut columns, mut batches, mut rows) = (vec![], vec![], vec![]);
        loop {
            match common::block_on(st.next()) {
                StreamEvent::Columns(c) => columns = c.into_iter().map(|c| c.name).collect(),
                StreamEvent::Rows(r) => {
                    batches.push(r.len());
                    rows.extend(r.iter().map(|row| text(&row[0]).map(str::to_owned)));
                }
                StreamEvent::Done => break,
                StreamEvent::Failed(e) => panic!("{name}: {e}"),
            }
        }
        assert_eq!(columns, vec!["seq"], "{name}");
        assert_eq!(batches, vec![2, 2, 1], "{name}");
        assert_eq!(rows.len(), 5, "{name}");

        // Filter-by-value reads bind their values.
        let mut st = common::block_on(s.stream(
            "SELECT seq FROM (SELECT 1 AS seq UNION ALL SELECT 2 UNION ALL SELECT 3) t WHERE seq >= $1",
            vec!["2".into()],
            10,
            false,
        ))
        .unwrap();
        let mut n = 0;
        loop {
            match common::block_on(st.next()) {
                StreamEvent::Rows(r) => n += r.len(),
                StreamEvent::Done => break,
                StreamEvent::Columns(_) => {}
                StreamEvent::Failed(e) => panic!("{name}: {e}"),
            }
        }
        assert_eq!(n, 2, "{name}");

        // An error is delivered as the last event, and the session works afterwards.
        let mut st =
            common::block_on(s.stream("SELECT * FROM phase16_no_such_table", vec![], 10, false))
                .unwrap();
        loop {
            match common::block_on(st.next()) {
                StreamEvent::Failed(CoreError::Db(e)) => {
                    assert_eq!(e.sqlstate, "42S02", "{name}");
                    break;
                }
                StreamEvent::Done => panic!("{name}: the missing table must fail"),
                other => {
                    let _ = other;
                }
            }
        }
        run_ok(&s, "SELECT 1");
    }
}

#[test]
fn cancel_until_idle_stops_a_running_sleep() {
    let _one = one_at_a_time();
    for (name, url) in servers() {
        let (rt, s) = connect(&url);
        let long = {
            let s = s.clone();
            std::thread::spawn(move || {
                common::block_on(s.execute("SELECT SLEEP(60)", ExecOptions::default()))
            })
        };
        // Wait until the actor is busy with it.
        let started = Instant::now();
        while s.state() != SessionState::Busy && started.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(200));
        let cancel_at = Instant::now();
        common::block_on(s.cancel_until_idle(&rt, Duration::from_secs(10))).unwrap();
        assert!(
            cancel_at.elapsed() < Duration::from_secs(3),
            "{name}: took {:?}",
            cancel_at.elapsed()
        );
        let r = long.join().unwrap().unwrap();
        // SLEEP answers 1 when it is interrupted: either that or an error is a stopped statement.
        match r.outcome {
            StatementOutcome::Rows(rs) => assert_eq!(text(&rs.rows[0][0]), Some("1"), "{name}"),
            StatementOutcome::Error(_) => {}
            other => panic!("{name}: {other:?}"),
        }
        // The session is usable, and the next statement is not hit by a late kill.
        let r = exec(&s, "SELECT SLEEP(0.3)");
        let StatementOutcome::Rows(rs) = &r.outcome else {
            panic!("{name}: {:?}", r.outcome)
        };
        assert_eq!(
            text(&rs.rows[0][0]),
            Some("0"),
            "{name}: SLEEP ran to its end"
        );
    }
}

#[test]
fn cancel_when_idle_returns_immediately_and_kills_nothing() {
    let _one = one_at_a_time();
    for (name, url) in servers() {
        let (rt, s) = connect(&url);
        let started = Instant::now();
        common::block_on(s.cancel_until_idle(&rt, Duration::from_secs(5))).unwrap();
        assert!(started.elapsed() < Duration::from_secs(2), "{name}");
        // A plain cancel on an idle session changes nothing either: no `KILL` reaches the server.
        let before = kill_count(&s);
        common::block_on(s.cancel(&rt)).unwrap();
        common::block_on(s.cancel_until_idle(&rt, Duration::from_secs(1))).unwrap();
        assert_eq!(
            kill_count(&s),
            before,
            "{name}: an idle session is never killed"
        );
        let r = exec(&s, "SELECT SLEEP(0.2)");
        let StatementOutcome::Rows(rs) = &r.outcome else {
            panic!("{name}")
        };
        assert_eq!(text(&rs.rows[0][0]), Some("0"), "{name}");
    }
}

#[test]
fn a_statement_timeout_stops_the_statement_and_keeps_the_session() {
    let _one = one_at_a_time();
    for (name, url) in servers() {
        let (_rt, s) = connect(&url);
        let started = Instant::now();
        let r = common::block_on(s.execute(
            "SELECT SLEEP(30)",
            ExecOptions {
                statement_timeout: Some(Duration::from_millis(500)),
                ..Default::default()
            },
        ))
        .unwrap();
        assert!(started.elapsed() < Duration::from_secs(5), "{name}");
        match r.outcome {
            StatementOutcome::Error(e) => assert_eq!(e.sqlstate, "57014", "{name}"),
            // SLEEP answers 1 when interrupted, which is also a stopped statement.
            StatementOutcome::Rows(rs) => assert_eq!(text(&rs.rows[0][0]), Some("1"), "{name}"),
            other => panic!("{name}: {other:?}"),
        }
        run_ok(&s, "SELECT 1");
    }
}

#[test]
fn a_read_only_profile_refuses_a_write_before_it_runs() {
    let _one = one_at_a_time();
    for (name, url) in servers() {
        let rt = DriverRuntime::with_defaults().unwrap();
        let (mut p, pw) = common::profile(&url);
        p.read_only = true;
        p.session = SessionOptions::default();
        let s = common::block_on(SessionHandle::connect(&rt, &p, pw)).unwrap();
        assert!(s.info().read_only, "{name}");
        let r = exec(&s, "CREATE TABLE phase16_ro_never (id INT)");
        let StatementOutcome::Error(e) = &r.outcome else {
            panic!(
                "{name}: a read-only session must refuse DDL: {:?}",
                r.outcome
            )
        };
        // 1792: "cannot execute statement in a READ ONLY transaction".
        assert!(
            e.detail.as_deref().unwrap_or("").contains("1792"),
            "{name}: {e:?}"
        );
    }
}

#[test]
fn dropping_a_stream_early_stops_the_statement_and_keeps_the_session() {
    let _one = one_at_a_time();
    for (name, url) in servers() {
        let (_rt, s) = connect(&url);
        // 3M rows from a cross join: far more than the channel and the socket buffer hold.
        let mut st = common::block_on(s.stream(
            "SELECT a.seq FROM (SELECT 1 AS seq UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT 7 UNION ALL SELECT 8 UNION ALL SELECT 9 UNION ALL SELECT 10) a, (SELECT 1 FROM information_schema.columns LIMIT 300000) b",
            vec![],
            100,
            false,
        ))
        .unwrap();
        loop {
            if let StreamEvent::Rows(_) = common::block_on(st.next()) {
                break;
            }
        }
        drop(st);
        let started = Instant::now();
        let r = exec(&s, "SELECT SLEEP(0.2)");
        let StatementOutcome::Rows(rs) = &r.outcome else {
            panic!("{name}: {:?}", r.outcome)
        };
        assert_eq!(
            text(&rs.rows[0][0]),
            Some("0"),
            "{name}: the next statement ran to its end"
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{name}: {:?}",
            started.elapsed()
        );
    }
}

#[test]
fn the_transaction_state_follows_begin_commit_and_ddl() {
    let _one = one_at_a_time();
    for (name, url) in servers() {
        let (_rt, s) = connect(&url);
        let tx = |sql: &str| exec(&s, sql).tx;
        assert_eq!(tx("SELECT 1"), saveslot_core::TxStatus::Idle, "{name}");
        assert_eq!(
            tx("START TRANSACTION"),
            saveslot_core::TxStatus::InTransaction,
            "{name}"
        );
        assert_eq!(
            tx("SELECT 1"),
            saveslot_core::TxStatus::InTransaction,
            "{name}"
        );
        assert_eq!(tx("ROLLBACK"), saveslot_core::TxStatus::Idle, "{name}");
        assert_eq!(
            tx("BEGIN"),
            saveslot_core::TxStatus::InTransaction,
            "{name}"
        );
        // DDL commits implicitly (the server's own rule, which `TRANSACTIONAL_DDL` leaves unset).
        assert_eq!(
            tx("CREATE TABLE phase16_tx_ddl (a INT)"),
            saveslot_core::TxStatus::Idle,
            "{name}"
        );
        // The server agrees: the table survives a rollback.
        assert_eq!(tx("ROLLBACK"), saveslot_core::TxStatus::Idle, "{name}");
        run_ok(&s, "DROP TABLE phase16_tx_ddl");
        assert_eq!(s.tx_status(), saveslot_core::TxStatus::Idle, "{name}");
    }
}

#[test]
fn a_manual_transaction_can_be_rolled_back_and_a_savepoint_released() {
    use saveslot_core::{
        Isolation, Savepoints, StatementClass, TxMode, TxStatus, begin_before, classify_statement,
    };
    let _one = one_at_a_time();
    for (name, url) in servers() {
        let (_rt, s) = connect(&url);
        let dialect = s.info().dialect();
        let caps = s.info().capabilities;
        run_ok(&s, "DROP TABLE IF EXISTS phase16_tx_manual");
        run_ok(
            &s,
            "CREATE TABLE phase16_tx_manual (id INT PRIMARY KEY) ENGINE=InnoDB",
        );
        let count = |s: &SessionHandle| {
            let rs =
                common::block_on(s.query("SELECT count(*) FROM phase16_tx_manual", 1)).unwrap();
            text(&rs.rows[0][0]).unwrap().to_owned()
        };
        // Row 100 is the lock target: a SERIALIZABLE transaction that reads it holds a shared
        // lock, which a second session's `UPDATE` waits on (`@@transaction_isolation` shows the
        // session's level, not the one `SET TRANSACTION` gave the running transaction).
        run_ok(&s, "INSERT INTO phase16_tx_manual VALUES (100)");
        let other = connect(&url);
        run_ok(&other.1, "SET SESSION innodb_lock_wait_timeout = 1");
        let blocked = || {
            matches!(
                exec(
                    &other.1,
                    "UPDATE phase16_tx_manual SET id = 100 WHERE id = 100"
                )
                .outcome,
                StatementOutcome::Error(_)
            )
        };

        // Manual mode opens the transaction before the first statement, at the chosen level.
        let insert = "INSERT INTO phase16_tx_manual VALUES (1)";
        assert_eq!(classify_statement(insert), StatementClass::Write, "{name}");
        let begin = begin_before(
            TxMode::Manual,
            s.tx_status().is_open(),
            classify_statement(insert),
            Isolation::Serializable,
            caps,
        )
        .expect("manual mode begins");
        for statement in &begin {
            run_ok(&s, statement);
        }
        assert_eq!(s.tx_status(), TxStatus::InTransaction, "{name}");
        run_ok(&s, insert);
        run_ok(&s, "SELECT * FROM phase16_tx_manual WHERE id = 100");
        assert!(blocked(), "{name}: the transaction runs at SERIALIZABLE");

        // A savepoint, more work, a rollback to it, a release.
        run_ok(&s, &Savepoints::create_sql(dialect, "sp 1").unwrap());
        run_ok(&s, "INSERT INTO phase16_tx_manual VALUES (2)");
        assert_eq!(count(&s), "3", "{name}");
        run_ok(&s, &Savepoints::rollback_sql(dialect, "sp 1").unwrap());
        assert_eq!(count(&s), "2", "{name}");
        assert_eq!(
            s.tx_status(),
            TxStatus::InTransaction,
            "{name}: rolling back to a savepoint keeps the transaction"
        );
        run_ok(&s, &Savepoints::release_sql(dialect, "sp 1").unwrap());
        let gone = exec(&s, &Savepoints::rollback_sql(dialect, "sp 1").unwrap());
        assert!(
            matches!(gone.outcome, StatementOutcome::Error(_)),
            "{name}: a released savepoint is gone"
        );

        // A rollback ends it, and the next transaction is back at the server's level: the `SET`
        // applied to one transaction only.
        assert_eq!(exec(&s, "ROLLBACK").tx, TxStatus::Idle, "{name}");
        assert_eq!(count(&s), "1", "{name}");
        run_ok(&s, "START TRANSACTION");
        run_ok(&s, "SELECT * FROM phase16_tx_manual WHERE id = 100");
        assert!(
            !blocked(),
            "{name}: the level lasted for one transaction only"
        );
        run_ok(&s, "ROLLBACK");
        run_ok(&s, "DROP TABLE phase16_tx_manual");
    }
}

#[test]
fn a_session_is_idle_by_the_time_its_reply_arrives() {
    let _one = one_at_a_time();
    for (name, url) in servers() {
        let (_rt, s) = connect(&url);
        // Otherwise a cancel sent right after a reply still kills, and can hit the next statement.
        for i in 0..200 {
            common::block_on(s.query("SELECT 1", 1)).unwrap();
            assert_eq!(s.state(), SessionState::Idle, "{name}: query {i}");
            exec(&s, "SELECT 1");
            assert_eq!(s.state(), SessionState::Idle, "{name}: statement {i}");
            common::block_on(s.ping()).unwrap();
            assert_eq!(s.state(), SessionState::Idle, "{name}: ping {i}");
        }
        for i in 0..50 {
            common::block_on(s.list_activity()).unwrap();
            assert_eq!(s.state(), SessionState::Idle, "{name}: engine call {i}");
        }
    }
}
