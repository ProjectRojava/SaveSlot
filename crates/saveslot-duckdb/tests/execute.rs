//! Running statements: tags, transactions, row limits, timeouts and streaming.

mod common;

use std::time::{Duration, Instant};

use common::{check, memory, profile, rows, run, text};
use saveslot_core::{
    CoreError, DbError, DuckDbOpenMode, ExecOptions, ExecResult, StatementOutcome, StreamEvent,
    TxStatus,
};
use saveslot_duckdb::Engine;

const ENDLESS: &str = "SELECT count(*) FROM range(1000000000000)";

fn engine() -> Engine {
    Engine::open(&memory()).unwrap()
}

fn execute(engine: &mut Engine, sql: &str) -> ExecResult {
    engine.execute(sql, ExecOptions::default())
}

fn error(result: ExecResult) -> DbError {
    match result.outcome {
        StatementOutcome::Error(e) => e,
        other => panic!("not an error: {other:?}"),
    }
}

fn command(result: ExecResult) -> (String, u64) {
    match result.outcome {
        StatementOutcome::Command { tag, rows_affected } => (tag, rows_affected),
        other => panic!("not a command: {other:?}"),
    }
}

fn timed(ms: u64) -> ExecOptions {
    ExecOptions {
        statement_timeout: Some(Duration::from_millis(ms)),
        ..ExecOptions::default()
    }
}

#[test]
fn commands_say_what_they_did() {
    let mut engine = engine();
    for (sql, tag, affected) in [
        (
            "CREATE TABLE phase19_t (i INTEGER PRIMARY KEY, v INTEGER)",
            "CREATE TABLE",
            0,
        ),
        (
            "INSERT INTO phase19_t VALUES (1, 1), (2, 2)",
            "INSERT 0 2",
            2,
        ),
        ("UPDATE phase19_t SET v = 3 WHERE i = 1", "UPDATE 1", 1),
        ("DELETE FROM phase19_t WHERE i = 2", "DELETE 1", 1),
        (
            "MERGE INTO phase19_t t USING (SELECT 5 AS i) s ON t.i = s.i \
             WHEN NOT MATCHED THEN INSERT VALUES (s.i, 0)",
            "MERGE 1",
            1,
        ),
        (
            "CREATE TABLE phase19_c AS SELECT * FROM range(3)",
            "CREATE TABLE",
            0,
        ),
        ("SET threads = 2", "SET", 0),
        ("DROP TABLE phase19_c", "DROP TABLE", 0),
    ] {
        assert_eq!(
            command(execute(&mut engine, sql)),
            (tag.into(), affected),
            "{sql}"
        );
    }
    let result = engine.query("DELETE FROM phase19_t", 10).unwrap();
    assert_eq!(result.command_tag.as_deref(), Some("DELETE 2"));
    assert!(result.columns.is_empty());
}

#[test]
fn only_as_many_rows_as_asked_for_are_read() {
    let mut engine = engine();
    let cut = engine.query("FROM range(10)", 3).unwrap();
    assert_eq!((cut.rows.len(), cut.truncated), (3, true));
    let whole = engine.query("FROM range(10)", 10).unwrap();
    assert_eq!((whole.rows.len(), whole.truncated), (10, false));
    let started = Instant::now();
    let endless = engine.query("FROM range(1000000000000)", 5).unwrap();
    assert_eq!(endless.rows.len(), 5);
    assert!(started.elapsed() < Duration::from_secs(20));
    check(&mut engine, "1 = 1");
}

#[test]
fn two_statements_in_one_call_are_refused_and_neither_runs() {
    let mut engine = engine();
    run(&mut engine, "CREATE TABLE phase19_t (i INTEGER)").unwrap();
    let e = error(execute(
        &mut engine,
        "INSERT INTO phase19_t VALUES (1); INSERT INTO phase19_t VALUES (2)",
    ));
    assert_eq!(e.sqlstate, "42601");
    check(&mut engine, "(SELECT count(*) FROM phase19_t) = 0");
    let nothing = execute(&mut engine, " -- nothing");
    assert_eq!(command(nothing), (String::new(), 0));
}

#[test]
fn an_error_points_at_the_character_it_is_about() {
    let mut engine = engine();
    run(&mut engine, "CREATE TABLE phase19_t (i INTEGER)").unwrap();
    for (sql, position) in [
        ("select 'é', nope from (select 1 a)", 13),
        ("-- é\nselect nope from (select 1 a)", 13),
        ("explain select nope from (select 1 a)", 16),
        (
            "with q as (select 1 a) insert into phase19_t select nope from q returning *",
            53,
        ),
    ] {
        let e = error(execute(&mut engine, sql));
        assert_eq!(e.position, Some(position), "{sql}: {}", e.message);
    }
    let e = error(execute(&mut engine, "SELECT * FROM phase19_nope"));
    assert_eq!(e.sqlstate, "42P01");
}

#[test]
fn an_error_inside_a_transaction_marks_it_failed() {
    let mut engine = engine();
    assert_eq!(execute(&mut engine, "BEGIN").tx, TxStatus::InTransaction);
    let failed = execute(&mut engine, "SELECT * FROM phase19_nope");
    assert_eq!(failed.tx, TxStatus::Failed);
    assert_eq!(error(failed).sqlstate, "42P01");
    assert_eq!(engine.tx_status(), TxStatus::Failed);
    let e = error(execute(&mut engine, "SELECT 1"));
    assert_eq!(e.sqlstate, "25P02");
    assert_eq!(execute(&mut engine, "ROLLBACK").tx, TxStatus::Idle);
}

#[test]
fn committing_a_failed_transaction_reports_rollback() {
    let mut engine = engine();
    run(&mut engine, "CREATE TABLE phase19_t (i INTEGER)").unwrap();
    for end in ["COMMIT", "end transaction;"] {
        run(&mut engine, "BEGIN").unwrap();
        run(&mut engine, "INSERT INTO phase19_t VALUES (1)").unwrap();
        error(execute(&mut engine, "SELECT * FROM phase19_nope"));
        let ended = execute(&mut engine, end);
        assert_eq!(ended.tx, TxStatus::Idle);
        assert_eq!(command(ended), ("ROLLBACK".into(), 0), "{end}");
        check(&mut engine, "(SELECT count(*) FROM phase19_t) = 0");
    }
    run(&mut engine, "BEGIN").unwrap();
    run(&mut engine, "INSERT INTO phase19_t VALUES (1)").unwrap();
    assert_eq!(command(execute(&mut engine, "COMMIT")).0, "COMMIT");
    check(&mut engine, "(SELECT count(*) FROM phase19_t) = 1");
}

#[test]
fn a_timeout_stops_the_statement_and_the_session_goes_on() {
    let mut engine = engine();
    let started = Instant::now();
    let e = error(engine.execute(ENDLESS, timed(200)));
    assert_eq!(e.sqlstate, "57014", "{}", e.message);
    assert_eq!(e.message, "statement timeout: cancelled after 0s");
    assert!(started.elapsed() < Duration::from_secs(20));
    let e = engine
        .query_timeout(ENDLESS, 10, Some(Duration::from_millis(200)))
        .unwrap_err();
    assert!(matches!(e, CoreError::Timeout), "{e:?}");
    // A deadline that has passed by the time the next statement runs does nothing to it.
    engine.execute("SELECT 1", timed(100));
    std::thread::sleep(Duration::from_millis(200));
    let after = engine.execute("FROM range(3000000) ORDER BY 1 DESC", timed(60_000));
    assert!(
        matches!(after.outcome, StatementOutcome::Rows(_)),
        "{:?}",
        after.outcome
    );
}

#[test]
fn a_timeout_leaves_a_read_only_session_outside_a_transaction() {
    let mut reading = memory();
    reading.read_only = true;
    let mut engine = Engine::open(&reading).unwrap();
    for _ in 0..3 {
        let failed = engine.execute(ENDLESS, timed(100));
        assert_eq!(failed.tx, TxStatus::Idle);
        assert_eq!(error(failed).sqlstate, "57014");
    }
}

#[test]
fn an_interrupt_from_another_thread_stops_the_statement() {
    let mut engine = engine();
    let handle = engine.interrupt_handle();
    let other = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        handle.interrupt();
    });
    let e = error(execute(&mut engine, ENDLESS));
    assert_eq!(e.sqlstate, "57014", "{}", e.message);
    assert!(!e.message.contains("timeout"), "{}", e.message);
    other.join().unwrap();
    check(&mut engine, "1 = 1");
}

#[test]
fn a_stream_sends_the_columns_the_rows_in_batches_and_then_done() {
    let mut engine = engine();
    let mut seen = Vec::new();
    let mut stream = |engine: &mut Engine, sql: &str, stop_after: usize| {
        seen.clear();
        engine.stream(sql, &[], 4, &mut |event| {
            seen.push(match event {
                StreamEvent::Columns(columns) => format!("columns {}", columns.len()),
                StreamEvent::Rows(batch) => format!("{} rows", batch.len()),
                StreamEvent::Done => "done".into(),
                StreamEvent::Failed(e) => format!("failed {e}"),
            });
            seen.len() < stop_after
        });
        seen.join(", ")
    };
    assert_eq!(
        stream(&mut engine, "FROM range(10)", 100),
        "columns 1, 4 rows, 4 rows, 2 rows, done"
    );
    assert_eq!(
        stream(&mut engine, "FROM range(10)", 2),
        "columns 1, 4 rows"
    );
    assert!(stream(&mut engine, "SELECT nope", 100).starts_with("failed "));
    check(&mut engine, "1 = 1");
}

#[test]
fn a_read_only_session_reads_streams_and_refuses_to_write() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("phase19.duckdb");
    let mut writer = Engine::open(&profile(&path, DuckDbOpenMode::Create)).unwrap();
    run(&mut writer, "CREATE TABLE phase19_t AS SELECT 1 AS i").unwrap();
    let mut reading = profile(&path, DuckDbOpenMode::ReadWrite);
    reading.read_only = true;
    let mut reader = Engine::open(&reading).unwrap();
    assert_eq!(text(&rows(&mut reader, "FROM phase19_t")), [[Some("1")]]);
    for sql in [
        "INSERT INTO phase19_t VALUES (2)",
        "INSERT INTO phase19_t VALUES (2) RETURNING *",
        "CREATE TABLE phase19_u (i INTEGER)",
    ] {
        let failed = execute(&mut reader, sql);
        assert_eq!(failed.tx, TxStatus::Idle);
        let e = error(failed);
        assert_eq!(e.sqlstate, "25006", "{sql}: {}", e.message);
    }
    let mut done = false;
    reader.stream("FROM phase19_t", &[], 10, &mut |event| {
        done |= matches!(event, StreamEvent::Done);
        true
    });
    assert!(done);
    assert_eq!(reader.tx_status(), TxStatus::Idle);
}
