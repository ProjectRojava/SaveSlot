//! The SQLite engine against real files: open modes, read-only enforcement, introspection, row
//! identity, paging through the dialect, editing with conflicts, streaming, cancel and timeouts.

use std::time::Duration;

use saveslot_core::{
    ApplyError, ApplyOptions, CellInput, ChangeSet, ConnectionProfile, CoreError, Dir, EngineKind,
    ExecOptions, PageRequest, PlanOptions, RelationKind, RelationRef, RowIdentity, RowKey,
    SqliteOpenMode, SqliteSettings, StatementOutcome, StreamEvent, TxStatus, build_page_query,
    dialect_for, plan,
};
use saveslot_sqlite::Engine;

fn open(path: &std::path::Path, mode: SqliteOpenMode) -> Result<Engine, CoreError> {
    let mut s = SqliteSettings::new(path);
    s.open_mode = mode;
    Engine::open(&ConnectionProfile::sqlite("t", s))
}

fn run(e: &mut Engine, sql: &str) -> StatementOutcome {
    e.execute(sql, ExecOptions::default()).outcome
}

/// A file holding `setup`.
fn file_with(setup: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    let mut e = open(&path, SqliteOpenMode::Create).unwrap();
    for span in saveslot_core::sql::split(setup) {
        if let StatementOutcome::Error(err) = run(&mut e, span.text(setup)) {
            panic!("setup failed: {}", err.message);
        }
    }
    (dir, path)
}

const SHOP: &str = "
    CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, score REAL);
    CREATE TABLE orders (
        id INTEGER PRIMARY KEY,
        customer_id INTEGER NOT NULL REFERENCES customers(id) ON DELETE CASCADE,
        note TEXT,
        data BLOB
    );
    CREATE INDEX orders_customer ON orders(customer_id);
    CREATE TABLE notes (body TEXT);
    CREATE VIEW big_orders AS SELECT * FROM orders WHERE id > 1;
    INSERT INTO customers VALUES (1, 'ann', 1.5), (2, 'bob', NULL);
    INSERT INTO orders VALUES (1, 1, 'first', x'00ff'), (2, 2, 'second', NULL);
    INSERT INTO notes VALUES ('a'), ('b');
";

#[test]
fn a_missing_file_is_refused_unless_creating() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("missing.db");
    assert!(matches!(
        open(&path, SqliteOpenMode::ReadWrite),
        Err(CoreError::Connect { .. })
    ));
    assert!(open(&path, SqliteOpenMode::Create).is_ok());
    assert!(path.is_file());
}

#[test]
fn a_file_that_is_not_a_database_fails_at_connect() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x.db");
    std::fs::write(
        &path,
        b"this is definitely not a SQLite database file at all",
    )
    .unwrap();
    let err = open(&path, SqliteOpenMode::ReadWrite).err().unwrap();
    assert!(
        err.to_string().contains("not a usable SQLite database"),
        "{err}"
    );
}

#[test]
fn a_read_only_profile_rejects_writes_in_sqlite_itself() {
    let (_d, path) = file_with(SHOP);
    let mut ro = open(&path, SqliteOpenMode::ReadOnly).unwrap();
    assert!(ro.info().read_only);
    let StatementOutcome::Error(e) = run(&mut ro, "INSERT INTO notes VALUES ('c')") else {
        panic!("the insert ran");
    };
    assert_eq!(e.sqlstate, "25006", "{}", e.message);
    // Reads still work.
    assert!(matches!(
        run(&mut ro, "SELECT * FROM notes"),
        StatementOutcome::Rows(_)
    ));
}

#[test]
fn server_info_and_capabilities_describe_sqlite() {
    let (_d, path) = file_with(SHOP);
    let e = open(&path, SqliteOpenMode::ReadWrite).unwrap();
    assert_eq!(e.info().engine, EngineKind::Sqlite);
    assert!(e.info().version_string.starts_with("SQLite 3."));
    assert_eq!(e.info().current_database, "main");
    assert!(e.ping().is_ok());
}

#[test]
fn introspection_lists_schemas_relations_and_describes_keys() {
    let (_d, path) = file_with(SHOP);
    let e = open(&path, SqliteOpenMode::ReadWrite).unwrap();
    let schemas: Vec<String> = e
        .list_schemas()
        .unwrap()
        .into_iter()
        .map(|s| s.name)
        .collect();
    // `temp` only appears once something was created in it.
    assert_eq!(schemas, ["main"]);
    let rels = e.list_relations("main").unwrap();
    let kinds: Vec<(&str, RelationKind)> = rels.iter().map(|r| (r.name.as_str(), r.kind)).collect();
    assert_eq!(
        kinds,
        [
            ("big_orders", RelationKind::View),
            ("customers", RelationKind::Table),
            ("notes", RelationKind::Table),
            ("orders", RelationKind::Table),
        ]
    );

    let orders = e.describe("main", "orders").unwrap();
    assert_eq!(
        orders.row_identity,
        RowIdentity::PrimaryKey(vec!["id".into()])
    );
    assert_eq!(orders.foreign_keys.len(), 1);
    assert_eq!(orders.foreign_keys[0].ref_table, "customers");
    assert_eq!(orders.foreign_keys[0].on_delete, "CASCADE");
    assert!(orders.indexes.iter().any(|i| i.name == "orders_customer"));

    let customers = e.describe("main", "customers").unwrap();
    assert_eq!(customers.referenced_by.len(), 1);
    assert_eq!(customers.unique_keys.len(), 1);
    assert_eq!(customers.unique_keys[0].columns, ["name"]);

    let view = e.describe("main", "big_orders").unwrap();
    assert!(!view.row_identity.is_editable());
    assert!(
        view.view_definition
            .unwrap()
            .contains("CREATE VIEW big_orders")
    );

    let ddl = e.ddl("main", "orders").unwrap();
    assert!(ddl.starts_with("CREATE TABLE orders"), "{ddl}");
    assert!(ddl.contains("CREATE INDEX orders_customer"), "{ddl}");
}

#[test]
fn a_table_without_a_primary_key_is_identified_by_its_hidden_rowid() {
    let (_d, path) = file_with(SHOP);
    let e = open(&path, SqliteOpenMode::ReadWrite).unwrap();
    let d = e.describe("main", "notes").unwrap();
    assert_eq!(
        d.row_identity,
        RowIdentity::PrimaryKey(vec!["rowid".into()])
    );
    assert!(d.column("rowid").unwrap().hidden);
    let cols = e.table_columns("main", "notes").unwrap();
    let rowid = cols.iter().find(|c| c.name == "rowid").unwrap();
    assert!(rowid.hidden && rowid.pk_position == Some(1));
}

#[test]
fn a_without_rowid_table_without_its_key_column_named_rowid_uses_its_primary_key() {
    let (_d, path) = file_with(
        "CREATE TABLE kv (k TEXT PRIMARY KEY, v) WITHOUT ROWID;
         CREATE TABLE shadow (rowid TEXT, _rowid_ TEXT, oid TEXT);",
    );
    let e = open(&path, SqliteOpenMode::ReadWrite).unwrap();
    assert_eq!(
        e.describe("main", "kv").unwrap().row_identity,
        RowIdentity::PrimaryKey(vec!["k".into()])
    );
    // Every rowid alias is shadowed by a real column: no way to address a row.
    assert!(
        !e.describe("main", "shadow")
            .unwrap()
            .row_identity
            .is_editable()
    );
}

#[test]
fn pages_are_read_as_text_with_sort_filter_and_limit() {
    let (_d, path) = file_with(SHOP);
    let mut e = open(&path, SqliteOpenMode::ReadWrite).unwrap();
    let req = PageRequest {
        computed: Vec::new(),
        table: RelationRef {
            database: "main".into(),
            schema: "main".into(),
            name: "orders".into(),
            kind: RelationKind::Table,
        },
        columns: vec!["id".into(), "note".into(), "data".into()],
        order: vec![("id".into(), Dir::Desc)],
        default_order: vec!["id".into()],
        filter: Some("customer_id > 0".into()),
        value_filters: vec![],
        limit: 1,
        offset: 1,
    };
    let q = build_page_query(dialect_for(EngineKind::Sqlite), &req, &[]).unwrap();
    let rs = e.query_params(&q.sql, &q.params).unwrap();
    assert_eq!(rs.rows.len(), 1);
    assert_eq!(rs.rows[0][0].as_str(), Some("1"));
    assert_eq!(rs.rows[0][2].as_str(), Some("\\x00ff"));
}

#[test]
fn a_page_computes_its_virtual_columns() {
    let (_d, path) = file_with(SHOP);
    let mut e = open(&path, SqliteOpenMode::ReadOnly).unwrap();
    let req = PageRequest {
        table: RelationRef {
            database: "main".into(),
            schema: "main".into(),
            name: "orders".into(),
            kind: RelationKind::Table,
        },
        columns: vec!["id".into(), "twice".into()],
        computed: vec![("twice".into(), "id * 2".into())],
        order: vec![],
        default_order: vec!["id".into()],
        filter: None,
        value_filters: vec![],
        limit: 1,
        offset: 0,
    };
    let q = build_page_query(dialect_for(EngineKind::Sqlite), &req, &[]).unwrap();
    let rs = e.query_params(&q.sql, &q.params).unwrap();
    let id: i64 = rs.rows[0][0].as_str().unwrap().parse().unwrap();
    assert_eq!(rs.rows[0][1].as_str(), Some((id * 2).to_string().as_str()));
}

#[test]
fn errors_carry_a_sqlstate_and_the_position_in_characters() {
    let (_d, path) = file_with(SHOP);
    let mut e = open(&path, SqliteOpenMode::ReadWrite).unwrap();
    let StatementOutcome::Error(err) = run(&mut e, "SELECT * FROM nowhere") else {
        panic!()
    };
    assert_eq!(err.sqlstate, "42P01");
    let StatementOutcome::Error(err) = run(&mut e, "SELECT 'é', * FROM notes WHERE nope = 1")
    else {
        panic!()
    };
    assert_eq!(err.sqlstate, "42703");
    assert_eq!(err.position, Some(32), "{err:?}");
    let StatementOutcome::Error(err) = run(&mut e, "INSERT INTO customers VALUES (1, 'x', 0)")
    else {
        panic!()
    };
    assert_eq!(err.sqlstate, "23505");
}

#[test]
fn transactions_are_tracked_after_every_statement() {
    let (_d, path) = file_with(SHOP);
    let mut e = open(&path, SqliteOpenMode::ReadWrite).unwrap();
    assert_eq!(
        e.execute("BEGIN", ExecOptions::default()).tx,
        TxStatus::InTransaction
    );
    let r = e.execute("UPDATE notes SET body = 'z'", ExecOptions::default());
    assert!(
        matches!(&r.outcome, StatementOutcome::Command { tag, rows_affected: 2 } if tag == "UPDATE 2")
    );
    assert_eq!(
        e.execute("ROLLBACK", ExecOptions::default()).tx,
        TxStatus::Idle
    );
    // A DDL statement does not report the previous statement's row count.
    let r = e.execute("CREATE TABLE t2 (a)", ExecOptions::default());
    assert!(matches!(
        r.outcome,
        StatementOutcome::Command {
            rows_affected: 0,
            ..
        }
    ));
}

fn edit_plan(e: &Engine, table: &str, cs: &ChangeSet) -> saveslot_core::EditPlan {
    let d = e.describe("main", table).unwrap();
    plan(
        &d,
        cs,
        PlanOptions {
            read_only: false,
            engine: EngineKind::Sqlite,
        },
    )
    .unwrap()
}

#[test]
fn edits_apply_in_one_transaction_and_a_stale_row_is_a_conflict() {
    let (_d, path) = file_with(SHOP);
    let mut e = open(&path, SqliteOpenMode::ReadWrite).unwrap();
    let key = RowKey(vec!["1".into()]);
    let mut cs = ChangeSet::default();
    cs.set_cell(
        &key,
        "score",
        Some("1.5".into()),
        CellInput::Value("2.5".into()),
    )
    .unwrap();
    let p = edit_plan(&e, "customers", &cs);
    assert!(
        p.statements[0].sql.contains("$1"),
        "{}",
        p.statements[0].sql
    );
    e.apply(&p, ApplyOptions::default()).unwrap();
    let rs = e
        .query(
            "SELECT typeof(score), score FROM customers WHERE id = 1",
            10,
        )
        .unwrap();
    // Bound as text, stored as REAL by the column's affinity.
    assert_eq!(rs.rows[0][0].as_str(), Some("real"));
    assert_eq!(rs.rows[0][1].as_str(), Some("2.5"));

    // Same edit again: the original value no longer matches.
    let err = e.apply(&p, ApplyOptions::default()).unwrap_err();
    assert!(matches!(err, ApplyError::Conflict { .. }), "{err:?}");
    assert_eq!(e.tx_status(), TxStatus::Idle, "the conflict rolled back");
}

#[test]
fn rows_of_a_rowid_table_can_be_updated_deleted_and_inserted() {
    let (_d, path) = file_with(SHOP);
    let mut e = open(&path, SqliteOpenMode::ReadWrite).unwrap();
    let mut cs = ChangeSet::default();
    cs.set_cell(
        &RowKey(vec!["1".into()]),
        "body",
        Some("a".into()),
        CellInput::Value("A".into()),
    )
    .unwrap();
    cs.mark_delete(
        &RowKey(vec!["2".into()]),
        [("body".to_owned(), Some("b".to_owned()))].into(),
    );
    let id = cs.add_row();
    cs.set_new_cell(id, "body", Some(CellInput::Value("c".into())))
        .unwrap();
    let out = e
        .apply(&edit_plan(&e, "notes", &cs), ApplyOptions::default())
        .unwrap();
    assert_eq!(out.inserted.len(), 1);
    let rs = e
        .query("SELECT body FROM notes ORDER BY rowid", 10)
        .unwrap();
    let bodies: Vec<_> = rs
        .rows
        .iter()
        .map(|r| r[0].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(bodies, ["A", "c"]);
}

#[test]
fn a_read_only_engine_refuses_an_edit_plan_before_begin() {
    let (_d, path) = file_with(SHOP);
    let rw = open(&path, SqliteOpenMode::ReadWrite).unwrap();
    let mut cs = ChangeSet::default();
    cs.set_cell(
        &RowKey(vec!["1".into()]),
        "body",
        Some("a".into()),
        CellInput::Value("A".into()),
    )
    .unwrap();
    let p = edit_plan(&rw, "notes", &cs);
    let mut ro = open(&path, SqliteOpenMode::ReadOnly).unwrap();
    assert!(matches!(
        ro.apply(&p, ApplyOptions::default()),
        Err(ApplyError::ReadOnly)
    ));
}

#[test]
fn streaming_sends_columns_then_batches_then_done() {
    let (_d, path) = file_with(
        "CREATE TABLE n (i INTEGER);
         WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < 250)
         INSERT INTO n SELECT x FROM c;",
    );
    let mut e = open(&path, SqliteOpenMode::ReadWrite).unwrap();
    let mut events = vec![];
    e.stream("SELECT i FROM n", &[], 100, &mut |ev| {
        events.push(ev);
        true
    });
    let sizes: Vec<String> = events
        .iter()
        .map(|ev| match ev {
            StreamEvent::Columns(c) => format!("cols {}", c.len()),
            StreamEvent::Rows(r) => format!("rows {}", r.len()),
            StreamEvent::Done => "done".into(),
            StreamEvent::Failed(e) => format!("failed {e}"),
        })
        .collect();
    assert_eq!(sizes, ["cols 1", "rows 100", "rows 100", "rows 50", "done"]);
}

const ENDLESS: &str =
    "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c) SELECT count(*) FROM c";

#[test]
fn a_statement_timeout_interrupts_a_runaway_query() {
    let (_d, path) = file_with(SHOP);
    let mut e = open(&path, SqliteOpenMode::ReadWrite).unwrap();
    let r = e.execute(
        ENDLESS,
        ExecOptions {
            max_rows: Some(10),
            statement_timeout: Some(Duration::from_millis(200)),
        },
    );
    let StatementOutcome::Error(err) = r.outcome else {
        panic!("the query finished")
    };
    assert_eq!(err.sqlstate, "57014");
    assert!(err.message.contains("statement timeout"), "{}", err.message);
}

#[test]
fn an_interrupt_from_another_thread_cancels_the_running_statement() {
    let (_d, path) = file_with(SHOP);
    let mut e = open(&path, SqliteOpenMode::ReadWrite).unwrap();
    let handle = e.interrupt_handle();
    let t = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        handle.interrupt();
    });
    let r = e.execute(ENDLESS, ExecOptions::default());
    t.join().unwrap();
    assert!(r.is_cancelled(), "{:?}", r.outcome);
    // The connection is usable afterwards.
    assert!(matches!(run(&mut e, "SELECT 1"), StatementOutcome::Rows(_)));
}
