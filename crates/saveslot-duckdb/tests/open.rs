//! Opening a session and keeping a read-only one to reading (ADR-109).

mod common;

use std::time::Duration;

use common::{check, memory, profile, refusal, run};
use saveslot_core::{ConnectionProfile, CoreError, DuckDbOpenMode, EngineKind};
use saveslot_duckdb::{Engine, registry};

const TABLES: &str = "SELECT count(*) FROM duckdb_tables() WHERE NOT temporary";

/// A number read past the engine, on a connection of its own to the same database.
fn count(profile: &ConnectionProfile, sql: &str) -> i64 {
    let lease = registry::open(profile).unwrap();
    lease
        .connection()
        .query_row(sql, [], |row| row.get(0))
        .unwrap()
}

#[test]
fn a_session_says_what_it_is_connected_to() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("phase19_info.duckdb");
    let engine = Engine::open(&profile(&file, DuckDbOpenMode::Create)).unwrap();
    let info = engine.info();
    assert_eq!(info.engine, EngineKind::DuckDb);
    assert_eq!(info.server_version, "2.0.1");
    assert_eq!(info.version_string, "DuckDB 2.0.1");
    assert_eq!(info.current_database, "phase19_info");
    assert!(!info.read_only);
    engine.ping().unwrap();
}

#[test]
fn a_session_starts_in_utc_and_in_the_database_the_profile_names() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("phase19_main.duckdb");
    let mut first = Engine::open(&profile(&file, DuckDbOpenMode::Create)).unwrap();
    check(&mut first, "current_setting('TimeZone') = 'UTC'");
    let other = dir.path().join("phase19_other.duckdb");
    run(
        &mut first,
        &format!("ATTACH '{}' AS \"phase19_Other db\"", other.display()),
    )
    .unwrap();
    let mut named = profile(&file, DuckDbOpenMode::ReadWrite);
    named.database = "phase19_Other db".into();
    let mut second = Engine::open(&named).unwrap();
    assert_eq!(second.info().current_database, "phase19_Other db");
    check(&mut second, "current_database() = 'phase19_Other db'");
    // A name that is not attached is left alone.
    named.database = "phase19_nothing".into();
    let third = Engine::open(&named).unwrap();
    assert_eq!(third.info().current_database, "phase19_main");
}

#[test]
fn the_startup_script_runs_and_a_failure_names_its_line() {
    let mut with = memory();
    with.session.startup_script =
        "CREATE TABLE phase19_a (i int);\n-- then\nINSERT INTO phase19_a VALUES (1);".into();
    let mut engine = Engine::open(&with).unwrap();
    check(&mut engine, "(SELECT count(*) FROM phase19_a) = 1");
    with.session.startup_script = "SELECT 1;\n\nSELECT * FROM phase19_nope;".into();
    let mut again = with.clone();
    again.id = uuid::Uuid::new_v4();
    let said = match Engine::open(&again) {
        Err(CoreError::Connect { details, .. }) => details,
        other => panic!("opened: {}", other.is_ok()),
    };
    assert!(
        said.starts_with("the startup script failed at line 3: "),
        "{said}"
    );
    assert!(said.contains("phase19_nope"), "{said}");
}

#[test]
fn two_statements_in_one_call_are_refused_and_neither_runs() {
    let ours = memory();
    let mut engine = Engine::open(&ours).unwrap();
    let (sqlstate, message) = refusal(
        &mut engine,
        "CREATE TABLE phase19_a (i int); CREATE TABLE phase19_b (i int)",
    );
    assert_eq!(sqlstate, "42601");
    assert!(message.contains("one statement"), "{message}");
    assert_eq!(count(&ours, TABLES), 0);
    run(&mut engine, "CREATE TABLE phase19_a (i int); -- done").unwrap();
    run(&mut engine, " ; -- nothing to run").unwrap();
}

#[test]
fn a_statement_can_be_interrupted_from_another_thread() {
    let mut engine = Engine::open(&memory()).unwrap();
    let interrupt = engine.interrupt_handle();
    let stop = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        interrupt.interrupt();
    });
    let (sqlstate, _) = refusal(
        &mut engine,
        "SELECT count(*) FROM range(100000000000) a(i) WHERE i % 7 = 3",
    );
    stop.join().unwrap();
    assert_eq!(sqlstate, "57014");
    engine.ping().unwrap();
}

/// Every way of writing that a read-only session is offered.
fn write_attempts(other: &str) -> Vec<String> {
    [
        "INSERT INTO phase19_t VALUES (2)",
        "UPDATE phase19_t SET i = 3",
        "DELETE FROM phase19_t",
        "TRUNCATE phase19_t",
        "CREATE TABLE phase19_new (i int)",
        "DROP TABLE phase19_t",
        "ALTER TABLE phase19_t ADD COLUMN j int",
        "EXPLAIN ANALYZE INSERT INTO phase19_t VALUES (2)",
        "WITH x AS (SELECT 2) INSERT INTO phase19_t SELECT * FROM x",
    ]
    .iter()
    .map(ToString::to_string)
    .chain([format!("COPY phase19_t FROM '{other}'")])
    .collect()
}

#[test]
fn a_read_only_session_refuses_writes_with_25006() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("phase19_ro.duckdb");
    let csv = dir.path().join("phase19_in.csv");
    std::fs::write(&csv, "i\n5\n").unwrap();
    {
        let mut writer = Engine::open(&profile(&file, DuckDbOpenMode::Create)).unwrap();
        run(&mut writer, "CREATE TABLE phase19_t (i int)").unwrap();
        run(&mut writer, "INSERT INTO phase19_t VALUES (1)").unwrap();
    }
    let ours = profile(&file, DuckDbOpenMode::ReadOnly);
    let mut reader = Engine::open(&ours).unwrap();
    assert!(reader.info().read_only);
    for sql in write_attempts(&csv.display().to_string()) {
        assert_eq!(refusal(&mut reader, &sql).0, "25006", "{sql}");
    }
    // Nor to a second database that the session attaches itself, for writing.
    let added = dir.path().join("phase19_added.duckdb");
    run(
        &mut reader,
        &format!("ATTACH '{}' AS added (READ_ONLY false)", added.display()),
    )
    .unwrap();
    assert_eq!(
        refusal(&mut reader, "CREATE TABLE added.t (i int)").0,
        "25006"
    );
    check(&mut reader, "(SELECT count(*) FROM phase19_t) = 1");
    // An in-memory database cannot be opened read-only, so the session is held to it.
    let mut in_memory = memory();
    in_memory.read_only = true;
    let mut engine = Engine::open(&in_memory).unwrap();
    assert!(engine.info().read_only);
    assert_eq!(
        refusal(&mut engine, "CREATE TABLE phase19_m (i int)").0,
        "25006"
    );
}

#[test]
fn a_read_only_session_refuses_writes_while_another_session_can_write() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("phase19_shared.duckdb");
    let csv = dir.path().join("phase19_in.csv");
    std::fs::write(&csv, "i\n5\n").unwrap();
    let writing = profile(&file, DuckDbOpenMode::Create);
    let mut writer = Engine::open(&writing).unwrap();
    run(&mut writer, "CREATE TABLE phase19_t (i int)").unwrap();
    run(&mut writer, "INSERT INTO phase19_t VALUES (1)").unwrap();

    let mut reading = profile(&file, DuckDbOpenMode::ReadWrite);
    reading.read_only = true;
    let mut reader = Engine::open(&reading).unwrap();
    assert!(reader.info().read_only);
    for sql in write_attempts(&csv.display().to_string()) {
        assert_eq!(refusal(&mut reader, &sql).0, "25006", "{sql}");
    }
    // Nor by ending the transaction SaveSlot holds it in, or by bringing a script along.
    for sql in [
        "SELECT 1; COMMIT; DELETE FROM phase19_t",
        "SELECT 1 /* /* */ */; COMMIT; DELETE FROM phase19_t",
        "SELECT `'`; COMMIT; DELETE FROM phase19_t; --'",
    ] {
        assert_eq!(refusal(&mut reader, sql).0, "42601", "{sql}");
    }
    let script = dir.path().join("phase19_script");
    std::fs::create_dir(&script).unwrap();
    std::fs::write(
        script.join("schema.sql"),
        "COMMIT;\nDELETE FROM phase19_t;\n",
    )
    .unwrap();
    std::fs::write(script.join("load.sql"), "").unwrap();
    for sql in [
        format!("IMPORT DATABASE '{}'", script.display()),
        format!("PRAGMA import_database('{}')", script.display()),
    ] {
        assert_eq!(refusal(&mut reader, &sql).0, "25006", "{sql}");
    }
    run(&mut reader, "PREPARE phase19_end AS COMMIT").ok();
    run(&mut reader, "EXECUTE phase19_end").ok();
    assert_eq!(refusal(&mut reader, "DELETE FROM phase19_t").0, "25006");
    assert_eq!(
        count(&writing, "SELECT count(*) FROM phase19_t WHERE i = 1"),
        1
    );
    assert_eq!(count(&writing, TABLES), 1);
    // The writer is not held back.
    run(&mut writer, "INSERT INTO phase19_t VALUES (2)").unwrap();
    check(&mut reader, "(SELECT count(*) FROM phase19_t) = 2");
}

#[test]
fn a_read_only_session_cannot_begin_a_writing_transaction() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("phase19_tx.duckdb");
    let writing = profile(&file, DuckDbOpenMode::Create);
    let mut writer = Engine::open(&writing).unwrap();
    run(&mut writer, "CREATE TABLE phase19_t (i int)").unwrap();
    let mut reading = profile(&file, DuckDbOpenMode::ReadWrite);
    reading.read_only = true;
    let mut reader = Engine::open(&reading).unwrap();

    for sql in ["BEGIN READ WRITE", "start transaction read write;"] {
        assert_eq!(refusal(&mut reader, sql).0, "25006", "{sql}");
    }
    for begin in ["BEGIN", "START TRANSACTION", "BEGIN WORK READ ONLY"] {
        run(&mut reader, begin).unwrap();
        assert_eq!(
            refusal(&mut reader, "INSERT INTO phase19_t VALUES (1)").0,
            "25006",
            "{begin}"
        );
        // The mistake spoils the transaction, as on PostgreSQL.
        assert_eq!(refusal(&mut reader, "SELECT 1").0, "25P02", "{begin}");
        run(&mut reader, "ROLLBACK").unwrap();
    }
    run(&mut reader, "BEGIN").unwrap();
    run(&mut reader, "SELECT * FROM phase19_t").unwrap();
    run(&mut reader, "COMMIT").unwrap();
    assert_eq!(
        refusal(&mut reader, "INSERT INTO phase19_t VALUES (1)").0,
        "25006"
    );
    assert_eq!(count(&writing, "SELECT count(*) FROM phase19_t"), 0);
}
