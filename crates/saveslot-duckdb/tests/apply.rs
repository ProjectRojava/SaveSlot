//! Applying a change set and running a schema change (design §10, ADR-109 §11). The edit plans are
//! the planner's own; the tables live in temporary files.

mod common;

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use common::{check, memory, profile, rows, run, text};
use saveslot_core::{
    ApplyError, ApplyOptions, CellInput, ChangeRef, ChangeSet, ColumnDef, DbError, DuckDbOpenMode,
    EditPlan, EngineKind, ExecOptions, Generated, ObjectRef, PlanError, PlanOptions,
    PlannedStatement, RelationKind, RowIdentity, RowKey, SchemaError, SchemaStatement,
    StatementKind, StatementOutcome, TableDescription, TxStatus, plan,
};
use saveslot_duckdb::Engine;
use tempfile::TempDir;

/// Two sessions of one database file.
fn two() -> (TempDir, Engine, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("phase19.duckdb");
    let first = Engine::open(&profile(&path, DuckDbOpenMode::Create)).unwrap();
    let second = Engine::open(&profile(&path, DuckDbOpenMode::ReadWrite)).unwrap();
    (dir, first, second)
}

fn engine() -> Engine {
    Engine::open(&memory()).unwrap()
}

/// The table as the explorer will describe it, with `id` as its primary key.
fn describe(engine: &mut Engine, table: &str) -> TableDescription {
    let columns = rows(engine, &format!("DESCRIBE {table}"));
    let columns = text(&columns)
        .into_iter()
        .zip(1..)
        .map(|(row, ordinal)| ColumnDef {
            ordinal,
            name: row[0].unwrap().to_owned(),
            type_name: row[1].unwrap().to_owned(),
            type_oid: 0,
            nullable: true,
            default: None,
            generated: Generated::None,
            hidden: false,
            comment: None,
            collation: None,
        })
        .collect();
    TableDescription {
        object: ObjectRef {
            database: "phase19".into(),
            schema: "main".into(),
            name: table.into(),
        },
        kind: RelationKind::Table,
        comment: None,
        columns,
        primary_key: None,
        unique_keys: vec![],
        foreign_keys: vec![],
        referenced_by: vec![],
        checks: vec![],
        indexes: vec![],
        partition: None,
        partition_of: None,
        view_definition: None,
        row_identity: RowIdentity::PrimaryKey(vec!["id".into()]),
    }
}

fn key(id: &str) -> RowKey {
    RowKey(vec![id.into()])
}

fn value(v: &str) -> CellInput {
    CellInput::Value(v.into())
}

/// Sets `column` of row `id` from `original` to `to`.
fn set(cs: &mut ChangeSet, id: &str, column: &str, original: Option<&str>, to: CellInput) {
    cs.set_cell(&key(id), column, original.map(str::to_owned), to)
        .unwrap();
}

fn planned(engine: &mut Engine, table: &str, cs: &ChangeSet) -> EditPlan {
    let options = PlanOptions {
        read_only: false,
        engine: EngineKind::DuckDb,
    };
    plan(&describe(engine, table), cs, options).unwrap()
}

#[allow(clippy::result_large_err)]
fn apply(engine: &mut Engine, plan: &EditPlan) -> Result<saveslot_core::ApplyOutcome, ApplyError> {
    engine.apply(plan, ApplyOptions::default())
}

#[allow(clippy::result_large_err)]
fn database_error(
    result: Result<saveslot_core::ApplyOutcome, ApplyError>,
) -> (Option<ChangeRef>, DbError) {
    match result {
        Err(ApplyError::Db { origin, error }) => (origin, error),
        other => panic!("not a database error: {other:?}"),
    }
}

/// A statement that changes nothing visible and takes a few seconds, so that another session can
/// act while the apply is running. `phase19_slow` must hold the row it names.
fn slow(rows: u64) -> PlannedStatement {
    PlannedStatement {
        sql: format!(
            "UPDATE phase19_slow SET v = v WHERE id = 1 AND (SELECT sum(range) FROM range({rows})) > 0"
        ),
        params: vec![],
        origin: ChangeRef::Update(key("slow")),
        kind: StatementKind::Update,
        expect_rows: 1,
        returning: vec![],
        fetch_after: None,
    }
}

/// Held by each test whose apply is slow. The gate that keeps commits out is one for the whole
/// process, so one such apply waiting behind another would start after its test's timer fired.
static SLOW: Mutex<()> = Mutex::new(());

/// Runs `sql` in `other` after `delay`, and hands the session back with what it said.
fn later(
    mut other: Engine,
    delay: u64,
    sql: &'static str,
) -> JoinHandle<(Engine, StatementOutcome)> {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(delay));
        let done = other.execute(sql, ExecOptions::default());
        (other, done.outcome)
    })
}

/// A type, the value a row starts with and the value it is edited to.
const TYPES: &[(&str, &str, &str)] = &[
    ("BOOLEAN", "true", "false"),
    ("TINYINT", "-128", "127"),
    ("UBIGINT", "0", "18446744073709551615"),
    ("HUGEINT", "1", "-170141183460469231731687303715884105728"),
    ("UHUGEINT", "1", "340282366920938463463374607431768211455"),
    (
        "BIGNUM",
        "1",
        "-123456789012345678901234567890123456789012345",
    ),
    (
        "DECIMAL(38,10)",
        "0.5",
        "1234567890123456789012345678.0123456789",
    ),
    ("FLOAT", "nan", "3.4028235e38"),
    ("DOUBLE", "-inf", "-0.0"),
    ("DATE", "infinity", "0044-03-15 (BC)"),
    ("TIME", "00:00:00", "23:59:59.999999"),
    ("TIMETZ", "01:02:03+00", "12:34:56+05:30"),
    ("TIMESTAMP", "-infinity", "2026-01-31 12:34:56.123456"),
    (
        "TIMESTAMP_NS",
        "2026-01-31 00:00:00",
        "2026-01-31 12:34:56.123456789",
    ),
    (
        "TIMESTAMPTZ",
        "2026-01-31 00:00:00+00",
        "2026-01-31 12:34:56.123456+05",
    ),
    ("INTERVAL", "1 day", "-1 year 2 months -3 days 04:05:06.789"),
    ("ENUM('a', 'it''s')", "a", "it's"),
    ("BIT", "1", "010101"),
    (
        "UUID",
        "00000000-0000-0000-0000-000000000000",
        "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11",
    ),
    ("JSON", "1", r#"{"a": [1, null]}"#),
    ("VARCHAR", "NULL", "a'b\"c\\d\ne\u{e9} $1"),
    ("BLOB", r"\x00\xFFab", r"\x5Cx"),
    (
        "VARCHAR[]",
        "[]",
        r#"['a', 'it\'s', NULL, 'NULL', '', '{,}']"#,
    ),
    ("VARCHAR[2]", "[x, y]", "[a, b]"),
    (
        "STRUCT(a VARCHAR, \"b c\" INTEGER[])",
        "{'a': '', 'b c': []}",
        "{'a': 'x, y', 'b c': [1, NULL]}",
    ),
    ("MAP(VARCHAR, VARCHAR)", "{}", "{'k=1'=v, '}'=''}"),
    ("BLOB[]", "[]", r"['\x00\xFFab']"),
    ("GEOMETRY", "POINT (0 0)", "LINESTRING (1 2, 3 4)"),
];

fn quoted(v: &str) -> String {
    format!("'{}'", v.replace('\'', "''"))
}

#[test]
fn an_edit_of_every_type_is_applied_without_loss() {
    let mut engine = engine();
    let columns: Vec<String> = TYPES
        .iter()
        .enumerate()
        .map(|(at, (ty, ..))| format!("c{at} {ty}"))
        .collect();
    let create = format!(
        "CREATE TABLE phase19_t (id INTEGER PRIMARY KEY, {})",
        columns.join(", ")
    );
    run(&mut engine, &create).unwrap();
    let values = |pick: fn(&(&'static str, &'static str, &'static str)) -> &'static str| {
        let list: Vec<String> = TYPES
            .iter()
            .map(|t| format!("{}::{}", quoted(pick(t)), t.0))
            .collect();
        list.join(", ")
    };
    let before = values(|t| t.1);
    let after = values(|t| t.2);
    run(
        &mut engine,
        &format!("INSERT INTO phase19_t VALUES (1, {before})"),
    )
    .unwrap();
    // The values as the grid shows them, both now and as they are to be.
    let held = rows(&mut engine, "FROM phase19_t");
    let wanted = rows(&mut engine, &format!("SELECT 1, {after}"));
    let (held, wanted) = (text(&held), text(&wanted));

    let mut cs = ChangeSet::new();
    for at in 0..TYPES.len() {
        let to = value(wanted[0][at + 1].unwrap());
        set(&mut cs, "1", &format!("c{at}"), held[0][at + 1], to);
    }
    let edit = planned(&mut engine, "phase19_t", &cs);
    assert_eq!(apply(&mut engine, &edit).unwrap().statements, 1);
    for (at, (ty, _, to)) in TYPES.iter().enumerate() {
        check(
            &mut engine,
            &format!(
                "(SELECT c{at} IS NOT DISTINCT FROM {}::{ty} FROM phase19_t)",
                quoted(to)
            ),
        );
    }

    // To NULL, checked against what was just written.
    let held = rows(&mut engine, "FROM phase19_t");
    let held = text(&held);
    let mut cs = ChangeSet::new();
    for at in 0..TYPES.len() {
        set(
            &mut cs,
            "1",
            &format!("c{at}"),
            held[0][at + 1],
            CellInput::Null,
        );
    }
    let edit = planned(&mut engine, "phase19_t", &cs);
    apply(&mut engine, &edit).unwrap();

    // A new row comes back as the grid would read it.
    let mut cs = ChangeSet::new();
    let new = cs.add_row();
    cs.set_new_cell(new, "id", Some(value("2"))).unwrap();
    for at in 0..TYPES.len() {
        let to = value(wanted[0][at + 1].unwrap());
        cs.set_new_cell(new, &format!("c{at}"), Some(to)).unwrap();
    }
    let edit = planned(&mut engine, "phase19_t", &cs);
    let outcome = apply(&mut engine, &edit).unwrap();
    let read = rows(&mut engine, "FROM phase19_t WHERE id = 2");
    let read: Vec<Option<String>> = text(&read)[0]
        .iter()
        .map(|v| v.map(str::to_owned))
        .collect();
    assert_eq!(outcome.inserted, [(new, read)]);

    // And the row can be deleted, checked against every value.
    let held = rows(&mut engine, "FROM phase19_t WHERE id = 2");
    let originals: BTreeMap<String, Option<String>> = (0..TYPES.len())
        .map(|at| (format!("c{at}"), text(&held)[0][at + 1].map(str::to_owned)))
        .collect();
    let mut cs = ChangeSet::new();
    cs.mark_delete(&key("2"), originals);
    let edit = planned(&mut engine, "phase19_t", &cs);
    apply(&mut engine, &edit).unwrap();
    check(&mut engine, "(SELECT count(*) FROM phase19_t) = 1");
}

#[test]
fn a_union_column_is_refused_before_begin_and_the_other_columns_can_be_edited() {
    let mut engine = engine();
    run(
        &mut engine,
        "CREATE TABLE phase19_t (id INTEGER PRIMARY KEY, u UNION(n INTEGER, s VARCHAR), name VARCHAR)",
    )
    .unwrap();
    run(&mut engine, "INSERT INTO phase19_t VALUES (1, 5, 'a')").unwrap();
    let options = PlanOptions {
        read_only: false,
        engine: EngineKind::DuckDb,
    };
    let mut cs = ChangeSet::new();
    set(&mut cs, "1", "u", Some("5"), value("6"));
    let refused = plan(&describe(&mut engine, "phase19_t"), &cs, options);
    assert!(matches!(refused, Err(PlanError::ColumnNotWritable { .. })));
    let mut cs = ChangeSet::new();
    set(&mut cs, "1", "name", Some("a"), value("b"));
    let edit = planned(&mut engine, "phase19_t", &cs);
    apply(&mut engine, &edit).unwrap();
    check(
        &mut engine,
        "(SELECT name = 'b' AND union_tag(u) = 'n' FROM phase19_t)",
    );
}

#[test]
fn a_key_another_session_just_added_is_a_duplicate_key_and_is_not_retried() {
    let (_dir, mut mine, mut other) = two();
    run(&mut mine, "CREATE TABLE phase19_t (id INTEGER PRIMARY KEY)").unwrap();
    run(&mut other, "INSERT INTO phase19_t VALUES (5)").unwrap();
    let mut cs = ChangeSet::new();
    let new = cs.add_row();
    cs.set_new_cell(new, "id", Some(value("5"))).unwrap();
    let edit = planned(&mut mine, "phase19_t", &cs);
    let (origin, error) = database_error(apply(&mut mine, &edit));
    assert_eq!(origin, Some(ChangeRef::Insert(new)));
    assert_eq!(error.sqlstate, "23505", "{}", error.message);
    assert_eq!(mine.tx_status(), TxStatus::Idle);
}

/// An apply does not see another session's uncommitted row: whoever commits second is refused.
#[test]
fn the_session_that_commits_a_key_second_is_the_one_refused() {
    let (_dir, mut mine, mut other) = two();
    run(&mut mine, "CREATE TABLE phase19_t (id INTEGER PRIMARY KEY)").unwrap();
    run(&mut other, "BEGIN").unwrap();
    run(&mut other, "INSERT INTO phase19_t VALUES (5)").unwrap();
    let mut cs = ChangeSet::new();
    let new = cs.add_row();
    cs.set_new_cell(new, "id", Some(value("5"))).unwrap();
    let edit = planned(&mut mine, "phase19_t", &cs);
    apply(&mut mine, &edit).unwrap();
    let refused = run(&mut other, "COMMIT").unwrap_err();
    assert!(refused.to_string().contains("duplicate key"), "{refused}");
    assert_eq!(other.tx_status(), TxStatus::Idle);
}

fn one_row_table(engine: &mut Engine) {
    run(
        engine,
        "CREATE TABLE phase19_t (id INTEGER PRIMARY KEY, v INTEGER)",
    )
    .unwrap();
    run(engine, "INSERT INTO phase19_t VALUES (1, 1), (2, 2)").unwrap();
}

#[test]
fn a_row_changed_by_another_session_is_a_conflict_and_nothing_is_applied() {
    let (_dir, mut mine, mut other) = two();
    one_row_table(&mut mine);
    let mut cs = ChangeSet::new();
    set(&mut cs, "1", "v", Some("1"), value("10"));
    set(&mut cs, "2", "v", Some("2"), value("20"));
    let edit = planned(&mut mine, "phase19_t", &cs);
    run(&mut other, "UPDATE phase19_t SET v = 3 WHERE id = 2").unwrap();
    let conflict = apply(&mut mine, &edit);
    assert_eq!(
        conflict,
        Err(ApplyError::Conflict {
            origin: ChangeRef::Update(key("2"))
        })
    );
    check(
        &mut mine,
        "(SELECT string_agg(v, ',' ORDER BY id) FROM phase19_t) = '1,3'",
    );
}

fn change_row_one(engine: &mut Engine) -> EditPlan {
    let mut cs = ChangeSet::new();
    set(&mut cs, "1", "v", Some("1"), value("10"));
    planned(engine, "phase19_t", &cs)
}

#[test]
fn a_write_conflict_is_retried_and_then_reported_as_a_changed_row() {
    let (_dir, mut mine, mut other) = two();
    one_row_table(&mut mine);
    let edit = change_row_one(&mut mine);
    run(&mut other, "BEGIN").unwrap();
    run(&mut other, "UPDATE phase19_t SET v = 7 WHERE id = 1").unwrap();
    let patient = ApplyOptions {
        max_attempts: 60,
        ..ApplyOptions::default()
    };
    let commits = later(other, 300, "COMMIT");
    assert_eq!(
        mine.apply(&edit, patient),
        Err(ApplyError::Conflict {
            origin: ChangeRef::Update(key("1"))
        })
    );
    commits.join().unwrap();
    check(&mut mine, "(SELECT v = 7 FROM phase19_t WHERE id = 1)");
}

#[test]
fn a_write_conflict_is_retried_until_the_other_session_lets_go() {
    let (_dir, mut mine, mut other) = two();
    one_row_table(&mut mine);
    let edit = change_row_one(&mut mine);
    run(&mut other, "BEGIN").unwrap();
    run(&mut other, "UPDATE phase19_t SET v = 7 WHERE id = 1").unwrap();
    let two_attempts = ApplyOptions {
        max_attempts: 2,
        ..ApplyOptions::default()
    };
    assert_eq!(
        mine.apply(&edit, two_attempts),
        Err(ApplyError::RetriesExhausted { attempts: 2 })
    );
    let patient = ApplyOptions {
        max_attempts: 60,
        ..ApplyOptions::default()
    };
    let lets_go = later(other, 300, "ROLLBACK");
    assert!(mine.apply(&edit, patient).unwrap().attempts > 1);
    lets_go.join().unwrap();
    check(&mut mine, "(SELECT v = 10 FROM phase19_t WHERE id = 1)");
}

/// DuckDB lets a `DELETE` remove a row that another session has changed since the transaction
/// began, so nothing else may commit while an apply runs.
#[test]
fn another_sessions_change_made_during_an_apply_is_never_lost() {
    let _alone = SLOW.lock().unwrap_or_else(PoisonError::into_inner);
    let (_dir, mut mine, other) = two();
    one_row_table(&mut mine);
    run(
        &mut mine,
        "CREATE TABLE phase19_slow (id INTEGER, v INTEGER)",
    )
    .unwrap();
    run(&mut mine, "INSERT INTO phase19_slow VALUES (1, 1)").unwrap();
    let mut cs = ChangeSet::new();
    let originals = BTreeMap::from([("v".to_owned(), Some("1".to_owned()))]);
    cs.mark_delete(&key("1"), originals);
    let mut edit = planned(&mut mine, "phase19_t", &cs);
    // It runs to the end: still going at 300 ms, and well within the 10 s the other commit waits,
    // on a slow machine too.
    edit.statements.insert(0, slow(1_000_000_000));
    let writes = later(other, 300, "UPDATE phase19_t SET v = 9 WHERE id = 1");
    apply(&mut mine, &edit).unwrap();
    let (_, said) = writes.join().unwrap();
    assert!(
        matches!(
            said,
            StatementOutcome::Command {
                rows_affected: 0,
                ..
            }
        ),
        "{said:?}"
    );
}

#[test]
fn an_interrupted_apply_is_rolled_back() {
    let _alone = SLOW.lock().unwrap_or_else(PoisonError::into_inner);
    let mut engine = engine();
    one_row_table(&mut engine);
    run(
        &mut engine,
        "CREATE TABLE phase19_slow (id INTEGER, v INTEGER)",
    )
    .unwrap();
    run(&mut engine, "INSERT INTO phase19_slow VALUES (1, 1)").unwrap();
    let mut edit = change_row_one(&mut engine);
    // Interrupted long before it could end.
    edit.statements.push(slow(3_000_000_000));
    let handle = engine.interrupt_handle();
    let cancel = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        handle.interrupt();
    });
    let (origin, error) = database_error(apply(&mut engine, &edit));
    cancel.join().unwrap();
    assert_eq!(origin, Some(ChangeRef::Update(key("slow"))));
    assert_eq!(error.sqlstate, "57014", "{}", error.message);
    assert_eq!(engine.tx_status(), TxStatus::Idle);
    check(&mut engine, "(SELECT v = 1 FROM phase19_t WHERE id = 1)");
}

/// A parent row that a child row points to.
fn referenced(engine: &mut Engine) {
    run(
        engine,
        "CREATE TABLE phase19_parent (id INTEGER PRIMARY KEY, v INTEGER, l INTEGER[])",
    )
    .unwrap();
    run(
        engine,
        "CREATE TABLE phase19_child (p INTEGER REFERENCES phase19_parent(id))",
    )
    .unwrap();
    run(
        engine,
        "INSERT INTO phase19_parent VALUES (1, 1, [1]), (2, 2, [2])",
    )
    .unwrap();
    run(engine, "INSERT INTO phase19_child VALUES (1)").unwrap();
}

#[test]
fn a_table_another_table_refers_to_can_be_edited() {
    let mut engine = engine();
    referenced(&mut engine);
    let mut cs = ChangeSet::new();
    set(&mut cs, "1", "v", Some("1"), value("10"));
    let new = cs.add_row();
    cs.set_new_cell(new, "id", Some(value("3"))).unwrap();
    let edit = planned(&mut engine, "phase19_parent", &cs);
    let outcome = apply(&mut engine, &edit).unwrap();
    assert_eq!(outcome.inserted[0].1[0].as_deref(), Some("3"));
    check(
        &mut engine,
        "(SELECT v = 10 FROM phase19_parent WHERE id = 1)",
    );
}

#[test]
fn a_list_in_such_a_table_reports_the_foreign_key_error_and_rolls_back() {
    let mut engine = engine();
    referenced(&mut engine);
    let mut cs = ChangeSet::new();
    set(&mut cs, "2", "v", Some("2"), value("20"));
    set(&mut cs, "1", "l", Some("[1]"), value("[5]"));
    let edit = planned(&mut engine, "phase19_parent", &cs);
    let (origin, error) = database_error(apply(&mut engine, &edit));
    assert_eq!(origin, Some(ChangeRef::Update(key("1"))));
    assert_eq!(error.sqlstate, "23503", "{}", error.message);
    assert_eq!(engine.tx_status(), TxStatus::Idle);
    check(&mut engine, "(SELECT sum(v) = 3 FROM phase19_parent)");
}

#[test]
fn an_error_in_the_second_statement_undoes_the_first() {
    let mut engine = engine();
    run(
        &mut engine,
        "CREATE TABLE phase19_t (id INTEGER PRIMARY KEY, v INTEGER CHECK (v < 100))",
    )
    .unwrap();
    run(&mut engine, "INSERT INTO phase19_t VALUES (1, 1), (2, 2)").unwrap();
    let mut cs = ChangeSet::new();
    set(&mut cs, "1", "v", Some("1"), value("10"));
    set(&mut cs, "2", "v", Some("2"), value("200"));
    let edit = planned(&mut engine, "phase19_t", &cs);
    let (origin, error) = database_error(apply(&mut engine, &edit));
    assert_eq!(origin, Some(ChangeRef::Update(key("2"))));
    assert_eq!(error.sqlstate, "23514", "{}", error.message);
    check(&mut engine, "(SELECT sum(v) = 3 FROM phase19_t)");
}

#[test]
fn an_open_transaction_or_a_read_only_profile_is_refused_before_begin() {
    let mut engine = engine();
    one_row_table(&mut engine);
    let edit = change_row_one(&mut engine);
    run(&mut engine, "BEGIN").unwrap();
    for _ in 0..2 {
        // Also once the transaction has failed.
        assert!(matches!(
            apply(&mut engine, &edit),
            Err(ApplyError::Session(_))
        ));
        let _ = run(&mut engine, "SELECT nope");
    }
    run(&mut engine, "ROLLBACK").unwrap();
    let mut reading = memory();
    reading.read_only = true;
    let mut reader = Engine::open(&reading).unwrap();
    assert_eq!(apply(&mut reader, &edit), Err(ApplyError::ReadOnly));
    check(&mut engine, "(SELECT v = 1 FROM phase19_t WHERE id = 1)");
}

#[test]
fn a_serialization_failure_at_commit_runs_the_whole_plan_again() {
    let mut engine = engine();
    one_row_table(&mut engine);
    let edit = change_row_one(&mut engine);
    let chaos = ApplyOptions {
        chaos: saveslot_core::Chaos::SerializationFailures(2),
        ..ApplyOptions::default()
    };
    assert_eq!(engine.apply(&edit, chaos).unwrap().attempts, 3);
    check(&mut engine, "(SELECT v = 10 FROM phase19_t WHERE id = 1)");
}

fn change(sql: &str) -> SchemaStatement {
    SchemaStatement::new(sql, "main.phase19")
}

#[test]
fn a_schema_change_runs_in_one_transaction() {
    let mut engine = engine();
    let statements = [
        change("CREATE TABLE phase19_a (i INTEGER)"),
        change("CREATE TABLE phase19_a (i INTEGER)"),
    ];
    let Err(SchemaError::Db {
        statement,
        applied,
        error,
    }) = engine.run_schema(&statements, true)
    else {
        panic!("the second must fail")
    };
    assert_eq!(
        (statement, applied, error.sqlstate.as_str()),
        (1, 0, "42P07")
    );
    assert_eq!(engine.tx_status(), TxStatus::Idle);
    check(&mut engine, "(SELECT count(*) = 0 FROM duckdb_tables())");
    assert_eq!(
        engine
            .run_schema(&statements[..1], true)
            .unwrap()
            .statements,
        1
    );
    check(&mut engine, "(SELECT count(*) = 1 FROM duckdb_tables())");
}

#[test]
fn without_a_transaction_the_statements_before_a_failure_stay() {
    let mut engine = engine();
    let statements = [
        change("CREATE TABLE phase19_a (i INTEGER)"),
        change("CREATE TABLE phase19_a (i INTEGER)"),
    ];
    let Err(SchemaError::Db { applied, .. }) = engine.run_schema(&statements, false) else {
        panic!("the second must fail")
    };
    assert_eq!(applied, 1);
    check(&mut engine, "(SELECT count(*) = 1 FROM duckdb_tables())");
}

#[test]
fn a_schema_change_is_refused_in_a_read_only_session_or_an_open_transaction() {
    let statements = [change("CREATE TABLE phase19_a (i INTEGER)")];
    let mut reading = memory();
    reading.read_only = true;
    let mut reader = Engine::open(&reading).unwrap();
    assert!(matches!(
        reader.run_schema(&statements, true),
        Err(SchemaError::ReadOnly)
    ));
    let mut engine = engine();
    run(&mut engine, "BEGIN").unwrap();
    assert!(matches!(
        engine.run_schema(&statements, true),
        Err(SchemaError::Session(_))
    ));
}

/// The text of a schema change can hold the user's own SQL, in a default or a view.
#[test]
fn schema_statements_are_checked_like_typed_ones_before_any_runs() {
    let (dir, mut mine, _other) = two();
    let path = dir.path().join("phase19.duckdb");
    let reads_the_file = format!(
        "CREATE VIEW phase19_v AS SELECT * FROM read_blob('{}')",
        path.display()
    );
    for (bad, sqlstate) in [
        (reads_the_file.as_str(), "55006"),
        ("CREATE TABLE phase19_b (i INTEGER); COMMIT", "42601"),
        ("INSTALL httpfs", "0A000"),
    ] {
        let statements = [change("CREATE TABLE phase19_a (i INTEGER)"), change(bad)];
        let Err(SchemaError::Db {
            statement,
            applied,
            error,
        }) = mine.run_schema(&statements, false)
        else {
            panic!("{bad} must be refused")
        };
        assert_eq!((statement, applied), (1, 0), "{bad}");
        assert_eq!(error.sqlstate, sqlstate, "{bad}: {}", error.message);
    }
    let mut check_of_rows = change("SELECT 1");
    check_of_rows.must_return_nothing = true;
    assert!(matches!(
        mine.run_schema(&[check_of_rows], true),
        Err(SchemaError::Session(_))
    ));
    check(&mut mine, "(SELECT count(*) = 0 FROM duckdb_tables())");
}
