//! Phase 13e: loading rows through `SessionHandle::load` on every engine, each on its own path
//! (COPY on PostgreSQL, multi-row INSERT on CockroachDB, a prepared INSERT on SQLite). Bad rows are
//! found under the batch's savepoint, a dropped loader rolls back, `commit_every` keeps what was
//! committed, and read-only sessions are refused. MySQL and MariaDB (16i) commit DDL by itself, so
//! there the load undoes a new or replaced table itself. Tables `phase13e_load*` and
//! `phase16i_load*`, dropped at the end.

use saveslot_conformance::{MYSQL_FAMILY, Target, block_on, exec, ok, targets};
use saveslot_core::load::{Creates, LoadColumn, LoadSpec, LoadTarget, create_table_sql, infer};
use saveslot_core::{Capabilities, Cell, EngineKind, ExecOptions, StatementOutcome, dialect_for};
use saveslot_pg::SessionHandle;

fn family(t: &Target) -> bool {
    MYSQL_FAMILY.contains(&t.engine)
}

/// Whether a refused row can be skipped: it takes a savepoint, which DuckDB does not have.
fn skips(t: &Target) -> bool {
    t.engine.capabilities().contains(Capabilities::SAVEPOINTS)
}

fn mysql_targets() -> impl Iterator<Item = Target> {
    targets().into_iter().filter(family)
}

fn spec(table: &str, cols: &[(&str, &str)]) -> LoadSpec {
    LoadSpec {
        target: LoadTarget {
            schema: None,
            table: table.into(),
            columns: cols
                .iter()
                .map(|(n, t)| LoadColumn {
                    name: (*n).into(),
                    type_name: (*t).into(),
                })
                .collect(),
        },
        creates: None,
        setup_sql: vec![],
        finish_sql: vec![],
        truncate: false,
        disable_triggers: false,
        commit_every: None,
    }
}

fn scalar(t: &Target, s: &SessionHandle, sql: &str) -> Option<String> {
    let r = block_on(s.execute(sql, ExecOptions::default())).expect("the session is open");
    ok(t, &r, sql);
    let StatementOutcome::Rows(rs) = r.outcome else {
        panic!("{}: no rows from {sql}", t.name());
    };
    rs.rows[0][0].as_str().map(str::to_owned)
}

fn rows(from: usize, to: usize) -> Vec<Vec<Cell>> {
    (from..to)
        .map(|i| {
            vec![
                Cell::text(i.to_string()),
                Cell::text((i * 2).to_string()),
                if i % 10 == 0 {
                    Cell::Null
                } else {
                    Cell::text(format!("row \"{i}\",\nok"))
                },
            ]
        })
        .collect()
}

fn create(t: &Target, s: &SessionHandle, table: &str) {
    t.drop_table(s, table);
    let sql = format!("CREATE TABLE {table} (id INTEGER PRIMARY KEY, n INTEGER NOT NULL, t TEXT)");
    ok(t, &exec(s, &sql), &sql);
}

const COLS: &[(&str, &str)] = &[("id", "integer"), ("n", "integer"), ("t", "text")];

#[test]
fn a_load_finds_bad_rows_and_loads_the_rest() {
    // DuckDB cannot skip a row; its own suite checks that it says so.
    for t in targets().into_iter().filter(skips) {
        let s = t.connect();
        let table = "phase13e_load";
        create(&t, &s, table);
        let mut l = block_on(s.load(spec(table, COLS))).expect("the load starts");
        let mut batch = rows(0, 2_500);
        // A duplicate key and a value that is not a number, in the middle of a statement.
        batch[1_200][0] = Cell::text("5");
        batch[2_100][1] = Cell::text("lots");
        let r = block_on(l.batch(batch, false)).expect("the batch runs");
        // SQLite's flexible typing stores the text in the INTEGER column: only the key fails.
        let sqlite = t.engine == EngineKind::Sqlite;
        let want: &[usize] = if sqlite { &[1_200] } else { &[1_200, 2_100] };
        assert_eq!(r.loaded, 2_500 - want.len() as u64, "{}", t.name());
        let failed: Vec<usize> = r.failed.iter().map(|f| f.index).collect();
        assert_eq!(failed, want, "{}", t.name());
        assert!(
            // MySQL reports a duplicate key as 23000.
            ["23505", "22P02", "23000"].contains(&r.failed[0].error.sqlstate.as_str()),
            "{}: {:?}",
            t.name(),
            r.failed[0].error
        );
        let r = block_on(l.batch(rows(2_500, 2_600), false)).unwrap();
        assert_eq!((r.loaded, r.failed.len()), (100, 0));
        let total = 2_600 - want.len() as u64;
        assert_eq!(block_on(l.finish()).unwrap(), total);
        let count = format!("SELECT count(*) FROM {table}");
        assert_eq!(
            scalar(&t, &s, &count),
            Some(total.to_string()),
            "{}",
            t.name()
        );
        let one = format!("SELECT t FROM {table} WHERE id = 7");
        assert_eq!(scalar(&t, &s, &one).as_deref(), Some("row \"7\",\nok"));
        let null = format!("SELECT count(*) FROM {table} WHERE t IS NULL");
        // Every tenth row has a NULL `t`; both bad rows are such rows.
        let nulls = 260 - want.len();
        assert_eq!(
            scalar(&t, &s, &null),
            Some(nulls.to_string()),
            "{}",
            t.name()
        );
        t.drop_table(&s, table);
    }
}

#[test]
fn stopping_or_dropping_the_loader_rolls_back_what_was_not_committed() {
    for t in targets() {
        let s = t.connect();
        let table = "phase13e_load_stop";
        create(&t, &s, table);
        // stop_at_first reports only the first bad row; dropping the loader then rolls back.
        let mut l = block_on(s.load(spec(table, COLS))).unwrap();
        let mut batch = rows(0, 50);
        batch[10][1] = Cell::Null;
        batch[20][1] = Cell::Null;
        let r = block_on(l.batch(batch, true)).unwrap();
        assert_eq!(r.failed.len(), 1);
        assert_eq!(r.failed[0].index, 10);
        let not_null = if family(&t) { "23000" } else { "23502" };
        assert_eq!(r.failed[0].error.sqlstate, not_null, "{}", t.name());
        drop(l);
        let count = format!("SELECT count(*) FROM {table}");
        assert_eq!(scalar(&t, &s, &count).as_deref(), Some("0"), "{}", t.name());

        // commit_every keeps the committed batches when the load is abandoned.
        let mut every = spec(table, COLS);
        every.commit_every = Some(100);
        let mut l = block_on(s.load(every)).unwrap();
        block_on(l.batch(rows(0, 100), !skips(&t))).unwrap();
        block_on(l.batch(rows(100, 150), !skips(&t))).unwrap();
        drop(l);
        assert_eq!(
            scalar(&t, &s, &count).as_deref(),
            Some("100"),
            "{}",
            t.name()
        );

        // Truncate first, in the same transaction.
        let mut again = spec(table, COLS);
        again.truncate = true;
        let mut l = block_on(s.load(again)).unwrap();
        block_on(l.batch(rows(500, 503), !skips(&t))).unwrap();
        assert_eq!(block_on(l.finish()).unwrap(), 3);
        assert_eq!(scalar(&t, &s, &count).as_deref(), Some("3"), "{}", t.name());
        t.drop_table(&s, table);
    }
}

#[test]
fn true_and_false_from_a_file_count_as_such_in_a_new_table() {
    for t in targets() {
        let s = t.connect();
        let table = "phase19_load_bool";
        t.drop_table(&s, table);
        // The type the import guesses for these values, as it creates the table.
        let values = ["true", "f", "TRUE"];
        let ty = infer(values.map(Some)).type_name(t.engine);
        let mut sp = spec(table, &[("ok", ty)]);
        sp.creates = Some(Creates::NewTable);
        sp.setup_sql = vec![create_table_sql(dialect_for(t.engine), &sp.target).unwrap()];
        let mut l = block_on(s.load(sp)).expect("create and load");
        let batch = values.map(|v| vec![Cell::text(v)]).to_vec();
        let r = block_on(l.batch(batch, !skips(&t))).unwrap();
        assert_eq!(r.loaded, 3, "{}: {:?}", t.name(), r.failed);
        block_on(l.finish()).unwrap();
        let trues = format!("SELECT count(*) FROM {table} WHERE ok");
        assert_eq!(scalar(&t, &s, &trues).as_deref(), Some("2"), "{}", t.name());
        t.drop_table(&s, table);
    }
}

#[test]
fn a_new_table_is_created_in_the_load_and_bytes_load_as_bytes() {
    for t in targets() {
        let s = t.connect();
        let table = "phase13e_load_new";
        t.drop_table(&s, table);
        let bytes = match t.engine {
            EngineKind::Sqlite => "BLOB",
            EngineKind::MySql | EngineKind::MariaDb => "longblob",
            _ => "bytea",
        };
        let mut sp = spec(table, &[("id", "integer"), ("b", bytes)]);
        sp.creates = Some(Creates::NewTable);
        sp.setup_sql = vec![create_table_sql(dialect_for(t.engine), &sp.target).unwrap()];
        let mut l = block_on(s.load(sp)).expect("create and load");
        let r = block_on(l.batch(
            vec![
                vec![Cell::text("1"), Cell::text("\\x00ff10")],
                vec![Cell::text("2"), Cell::Null],
            ],
            !skips(&t),
        ))
        .unwrap();
        assert_eq!(r.loaded, 2, "{}: {:?}", t.name(), r.failed);
        block_on(l.finish()).unwrap();
        // `length` counts bytes on SQLite, MySQL and MariaDB.
        let len = if t.engine == EngineKind::Sqlite || family(&t) {
            format!("SELECT length(b) FROM {table} WHERE id = 1")
        } else {
            format!("SELECT octet_length(b) FROM {table} WHERE id = 1")
        };
        assert_eq!(scalar(&t, &s, &len).as_deref(), Some("3"), "{}", t.name());

        // A failed start (the table exists now) leaves nothing behind and the session usable.
        let mut dup = spec(table, &[("id", "integer")]);
        dup.creates = Some(Creates::NewTable);
        dup.setup_sql = vec![format!("CREATE TABLE {table} (id integer)")];
        assert!(block_on(s.load(dup)).is_err());
        let count = format!("SELECT count(*) FROM {table}");
        assert_eq!(scalar(&t, &s, &count).as_deref(), Some("2"), "{}", t.name());
        t.drop_table(&s, table);
    }
}

#[test]
fn read_only_sessions_refuse_to_load() {
    for t in targets() {
        let s = t.connect();
        let table = "phase13e_load_ro";
        create(&t, &s, table);
        let ro = t.connect_read_only();
        let e = block_on(ro.load(spec(table, COLS))).err().expect("refused");
        assert!(e.to_string().contains("read-only"), "{}: {e}", t.name());
        t.drop_table(&s, table);
    }
}

/// A failed load leaves no trace of its setup DDL: the new table and a dropped table both come
/// back as they were (CockroachDB would otherwise commit the DDL on its own, ADR-051).
#[test]
fn a_rolled_back_load_undoes_its_create_and_drop() {
    for t in targets().into_iter().filter(|t| !family(t)) {
        // MySQL and MariaDB: their DDL commits by itself; the replacement test below covers
        // what they can undo.
        let s = t.connect();
        let (new, old) = ("phase13h_load_new", "phase13h_load_old");
        for sql in [
            format!("DROP TABLE IF EXISTS {new}"),
            format!("DROP TABLE IF EXISTS {old}"),
            format!("CREATE TABLE {old} (id int PRIMARY KEY)"),
            format!("INSERT INTO {old} VALUES (1)"),
        ] {
            ok(&t, &exec(&s, &sql), &sql);
        }
        let mut sp = spec(new, &[("id", "int")]);
        sp.setup_sql = vec![
            format!("DROP TABLE {old}"),
            format!("CREATE TABLE {new} (id int PRIMARY KEY)"),
        ];
        let loader = block_on(s.load(sp)).unwrap();
        drop(loader);
        let after = exec(&s, &format!("SELECT count(*) FROM {old}"));
        match after.outcome {
            StatementOutcome::Rows(rs) => {
                assert_eq!(rs.rows[0][0].as_str(), Some("1"), "{}", t.name())
            }
            other => panic!(
                "{}: the dropped table did not come back: {other:?}",
                t.name()
            ),
        }
        assert!(
            matches!(
                exec(&s, &format!("SELECT 1 FROM {new}")).outcome,
                StatementOutcome::Error(_)
            ),
            "{}: the new table stayed",
            t.name()
        );
        ok(&t, &exec(&s, &format!("DROP TABLE {old}")), "drop");
    }
}

#[test]
fn a_value_the_server_would_truncate_is_a_failed_row_not_a_changed_one() {
    for t in mysql_targets() {
        let s = t.connect();
        let table = "phase16i_load_strict";
        t.drop_table(&s, table);
        // A lax session mode would store "abc" for "abcd" and only warn.
        ok(&t, &exec(&s, "SET SESSION sql_mode = ''"), "sql_mode");
        let sql = format!("CREATE TABLE {table} (id int PRIMARY KEY, v varchar(3))");
        ok(&t, &exec(&s, &sql), &sql);
        let mut l = block_on(s.load(spec(table, &[("id", "int"), ("v", "varchar(3)")]))).unwrap();
        let r = block_on(l.batch(
            vec![
                vec![Cell::text("1"), Cell::text("abc")],
                vec![Cell::text("2"), Cell::text("abcd")],
            ],
            false,
        ))
        .unwrap();
        assert_eq!((r.loaded, r.failed.len()), (1, 1), "{}", t.name());
        assert_eq!(r.failed[0].index, 1);
        assert_eq!(r.failed[0].error.sqlstate, "22001", "{}", t.name());
        block_on(l.finish()).unwrap();
        // The session's own mode is put back.
        let mode = scalar(&t, &s, "SELECT @@SESSION.sql_mode");
        assert_eq!(mode.as_deref(), Some(""), "{}", t.name());
        t.drop_table(&s, table);
    }
}

#[test]
fn an_abandoned_load_into_a_new_table_leaves_no_table() {
    for t in mysql_targets() {
        let s = t.connect();
        let table = "phase16i_load_gone";
        t.drop_table(&s, table);
        let mut sp = spec(table, &[("id", "int")]);
        sp.creates = Some(Creates::NewTable);
        sp.setup_sql = vec![create_table_sql(dialect_for(t.engine), &sp.target).unwrap()];
        let mut l = block_on(s.load(sp)).unwrap();
        block_on(l.batch(vec![vec![Cell::text("1")]], false)).unwrap();
        drop(l);
        let after = exec(&s, &format!("SELECT 1 FROM {table}"));
        assert!(
            matches!(after.outcome, StatementOutcome::Error(_)),
            "{}: the new table stayed",
            t.name()
        );
    }
}

#[test]
fn a_replacement_that_is_abandoned_puts_the_old_table_back_and_one_that_ends_drops_it() {
    for t in mysql_targets() {
        let s = t.connect();
        let table = "phase16i_load_replace";
        t.drop_table(&s, table);
        for sql in [
            format!("CREATE TABLE {table} (id int PRIMARY KEY)"),
            format!("INSERT INTO {table} VALUES (7)"),
        ] {
            ok(&t, &exec(&s, &sql), &sql);
        }
        let replacement = || {
            let mut sp = spec(table, &[("id", "int"), ("n", "int")]);
            sp.creates = Some(Creates::Replacement);
            sp.setup_sql = vec![
                format!("DROP TABLE IF EXISTS {table}"),
                create_table_sql(dialect_for(t.engine), &sp.target).unwrap(),
            ];
            sp
        };
        let mut l = block_on(s.load(replacement())).unwrap();
        block_on(l.batch(vec![vec![Cell::text("1"), Cell::text("2")]], false)).unwrap();
        drop(l);
        let old = format!("SELECT id FROM {table}");
        assert_eq!(scalar(&t, &s, &old).as_deref(), Some("7"), "{}", t.name());

        let mut l = block_on(s.load(replacement())).unwrap();
        block_on(l.batch(vec![vec![Cell::text("1"), Cell::text("2")]], false)).unwrap();
        assert_eq!(block_on(l.finish()).unwrap(), 1);
        assert_eq!(scalar(&t, &s, &old).as_deref(), Some("1"), "{}", t.name());
        // Nothing of the old table is left beside the new one.
        let left = format!(
            "SELECT count(*) FROM information_schema.tables WHERE table_schema = DATABASE() \
             AND table_name LIKE '{table}%'"
        );
        assert_eq!(scalar(&t, &s, &left).as_deref(), Some("1"), "{}", t.name());
        t.drop_table(&s, table);
    }
}

#[test]
fn a_table_others_reference_is_not_replaced() {
    for t in mysql_targets() {
        let s = t.connect();
        let (parent, child) = ("phase16i_load_parent", "phase16i_load_child");
        t.drop_table(&s, child);
        t.drop_table(&s, parent);
        for sql in [
            format!("CREATE TABLE {parent} (id int PRIMARY KEY)"),
            format!("CREATE TABLE {child} (id int, FOREIGN KEY (id) REFERENCES {parent} (id))"),
        ] {
            ok(&t, &exec(&s, &sql), &sql);
        }
        let mut sp = spec(parent, &[("id", "int")]);
        sp.creates = Some(Creates::Replacement);
        sp.setup_sql = vec![
            format!("DROP TABLE IF EXISTS {parent}"),
            create_table_sql(dialect_for(t.engine), &sp.target).unwrap(),
        ];
        let e = block_on(s.load(sp)).err().expect("refused");
        assert!(e.to_string().contains(child), "{}: {e}", t.name());
        ok(&t, &exec(&s, &format!("SELECT id FROM {child}")), "intact");
        t.drop_table(&s, child);
        t.drop_table(&s, parent);
    }
}

/// MySQL's `local_infile` is off by default: turn it on for one test and put it back.
struct Infile {
    root: SessionHandle,
    before: String,
}

impl Infile {
    fn on(t: &Target) -> Self {
        let root = t.root_session();
        let before = scalar(t, &root, "SELECT @@GLOBAL.local_infile").unwrap();
        ok(
            t,
            &exec(&root, "SET GLOBAL local_infile = 1"),
            "local_infile",
        );
        Self { root, before }
    }
}

impl Drop for Infile {
    fn drop(&mut self) {
        let sql = format!("SET GLOBAL local_infile = {}", self.before);
        let _ = block_on(self.root.execute(&sql, ExecOptions::default()));
    }
}

#[test]
fn load_data_carries_every_value_byte_for_byte_and_reports_the_rows_it_would_adjust() {
    for t in mysql_targets() {
        let _on = Infile::on(&t);
        let s = t.connect();
        assert!(
            s.info()
                .capabilities
                .contains(saveslot_core::Capabilities::LOCAL_INFILE),
            "{}",
            t.name()
        );
        let table = "phase16i_load_infile";
        t.drop_table(&s, table);
        let sql = format!(
            "CREATE TABLE {table} (id int PRIMARY KEY, v varchar(20), b varbinary(10), f bool)"
        );
        ok(&t, &exec(&s, &sql), &sql);
        let cols = &[
            ("id", "int"),
            ("v", "varchar(20)"),
            ("b", "varbinary(10)"),
            ("f", "tinyint(1)"),
        ];
        let values = [
            "tab\there",
            "line\nbreak\r",
            "back\\slash",
            "\\N",
            "NULL",
            "nul\0byte",
            "",
            "é😀 \"q\"",
        ];
        let mut batch: Vec<Vec<Cell>> = values
            .iter()
            .enumerate()
            .map(|(i, v)| {
                vec![
                    Cell::text(i.to_string()),
                    Cell::text(*v),
                    Cell::text("\\x00090a5cff"),
                    Cell::text("true"),
                ]
            })
            .collect();
        batch.push(vec![Cell::text("100"), Cell::Null, Cell::Null, Cell::Null]);
        let mut l = block_on(s.load(spec(table, cols))).unwrap();
        let r = block_on(l.batch(batch, false)).unwrap();
        assert_eq!(
            (r.loaded, r.failed.len()),
            (9, 0),
            "{}: {:?}",
            t.name(),
            r.failed
        );
        // A value too long for its column and a duplicate key: LOAD DATA would only warn.
        let r = block_on(l.batch(
            vec![
                vec![
                    Cell::text("200"),
                    Cell::text("fine"),
                    Cell::Null,
                    Cell::Null,
                ],
                vec![
                    Cell::text("201"),
                    Cell::text("x".repeat(21)),
                    Cell::Null,
                    Cell::Null,
                ],
                vec![Cell::text("0"), Cell::text("again"), Cell::Null, Cell::Null],
            ],
            false,
        ))
        .unwrap();
        let failed: Vec<usize> = r.failed.iter().map(|f| f.index).collect();
        assert_eq!((r.loaded, failed), (1, vec![1, 2]), "{}", t.name());
        block_on(l.finish()).unwrap();

        for (i, v) in values.iter().enumerate() {
            let got = scalar(&t, &s, &format!("SELECT v FROM {table} WHERE id = {i}"));
            assert_eq!(got.as_deref(), Some(*v), "{} row {i}", t.name());
        }
        let bytes = scalar(&t, &s, &format!("SELECT HEX(b) FROM {table} WHERE id = 0"));
        assert_eq!(bytes.as_deref(), Some("00090A5CFF"), "{}", t.name());
        let flag = scalar(&t, &s, &format!("SELECT f FROM {table} WHERE id = 0"));
        assert_eq!(flag.as_deref(), Some("1"), "{}", t.name());
        let nulls = format!(
            "SELECT count(*) FROM {table} WHERE id = 100 AND v IS NULL AND b IS NULL AND f IS NULL"
        );
        assert_eq!(scalar(&t, &s, &nulls).as_deref(), Some("1"), "{}", t.name());
        let count = format!("SELECT count(*) FROM {table}");
        assert_eq!(
            scalar(&t, &s, &count).as_deref(),
            Some("10"),
            "{}",
            t.name()
        );
        t.drop_table(&s, table);
    }
}

#[test]
fn a_table_that_cannot_roll_back_loads_row_by_row_and_is_not_emptied() {
    for t in mysql_targets() {
        let s = t.connect();
        let table = "phase16i_load_myisam";
        t.drop_table(&s, table);
        let sql = format!("CREATE TABLE {table} (id int PRIMARY KEY) ENGINE=MyISAM");
        ok(&t, &exec(&s, &sql), &sql);
        let mut l = block_on(s.load(spec(table, &[("id", "int")]))).unwrap();
        // Retrying a batch after a failed INSERT would add the first rows twice.
        let r = block_on(l.batch(
            vec![
                vec![Cell::text("1")],
                vec![Cell::text("2")],
                vec![Cell::text("1")],
            ],
            false,
        ))
        .unwrap();
        assert_eq!((r.loaded, r.failed.len()), (2, 1), "{}", t.name());
        block_on(l.finish()).unwrap();
        let count = format!("SELECT count(*) FROM {table}");
        assert_eq!(scalar(&t, &s, &count).as_deref(), Some("2"), "{}", t.name());

        let mut truncating = spec(table, &[("id", "int")]);
        truncating.truncate = true;
        let e = block_on(s.load(truncating)).err().expect("refused");
        assert!(
            e.to_string().contains("cannot be undone"),
            "{}: {e}",
            t.name()
        );
        assert_eq!(scalar(&t, &s, &count).as_deref(), Some("2"), "{}", t.name());
        t.drop_table(&s, table);
    }
}
