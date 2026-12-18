//! Phase 13e: loading rows through `SessionHandle::load` on every engine, each on its own path
//! (COPY on PostgreSQL, multi-row INSERT on CockroachDB, a prepared INSERT on SQLite). Bad rows are
//! found under the batch's savepoint, a dropped loader rolls back, `commit_every` keeps what was
//! committed, and read-only sessions are refused. Tables `phase13e_load*`, dropped at the end.

use saveslot_conformance::{MYSQL_FAMILY, Target, block_on, exec, ok, targets_skipping};
use saveslot_core::load::{LoadColumn, LoadSpec, LoadTarget};
use saveslot_core::{Cell, EngineKind, ExecOptions, StatementOutcome};
use saveslot_pg::SessionHandle;

const SKIP_MYSQL: &str = "bulk load arrives in 16i";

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
    for t in targets_skipping(&MYSQL_FAMILY, SKIP_MYSQL) {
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
            ["23505", "22P02"].contains(&r.failed[0].error.sqlstate.as_str()),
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
    for t in targets_skipping(&MYSQL_FAMILY, SKIP_MYSQL) {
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
        assert_eq!(r.failed[0].error.sqlstate, "23502", "{}", t.name());
        drop(l);
        let count = format!("SELECT count(*) FROM {table}");
        assert_eq!(scalar(&t, &s, &count).as_deref(), Some("0"), "{}", t.name());

        // commit_every keeps the committed batches when the load is abandoned.
        let mut every = spec(table, COLS);
        every.commit_every = Some(100);
        let mut l = block_on(s.load(every)).unwrap();
        block_on(l.batch(rows(0, 100), false)).unwrap();
        block_on(l.batch(rows(100, 150), false)).unwrap();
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
        block_on(l.batch(rows(500, 503), false)).unwrap();
        assert_eq!(block_on(l.finish()).unwrap(), 3);
        assert_eq!(scalar(&t, &s, &count).as_deref(), Some("3"), "{}", t.name());
        t.drop_table(&s, table);
    }
}

#[test]
fn a_new_table_is_created_in_the_load_and_bytes_load_as_bytes() {
    for t in targets_skipping(&MYSQL_FAMILY, SKIP_MYSQL) {
        let s = t.connect();
        let table = "phase13e_load_new";
        t.drop_table(&s, table);
        let bytes = if t.engine == EngineKind::Sqlite {
            "BLOB"
        } else {
            "bytea"
        };
        let mut sp = spec(table, &[("id", "integer"), ("b", bytes)]);
        sp.setup_sql = vec![saveslot_core::load::create_table_sql(&sp.target).unwrap()];
        let mut l = block_on(s.load(sp)).expect("create and load");
        let r = block_on(l.batch(
            vec![
                vec![Cell::text("1"), Cell::text("\\x00ff10")],
                vec![Cell::text("2"), Cell::Null],
            ],
            false,
        ))
        .unwrap();
        assert_eq!(r.loaded, 2, "{}: {:?}", t.name(), r.failed);
        block_on(l.finish()).unwrap();
        let len = if t.engine == EngineKind::Sqlite {
            format!("SELECT length(b) FROM {table} WHERE id = 1")
        } else {
            format!("SELECT octet_length(b) FROM {table} WHERE id = 1")
        };
        assert_eq!(scalar(&t, &s, &len).as_deref(), Some("3"), "{}", t.name());

        // A failed start (the table exists now) leaves nothing behind and the session usable.
        let mut dup = spec(table, &[("id", "integer")]);
        dup.setup_sql = vec![format!("CREATE TABLE {table} (id integer)")];
        assert!(block_on(s.load(dup)).is_err());
        let count = format!("SELECT count(*) FROM {table}");
        assert_eq!(scalar(&t, &s, &count).as_deref(), Some("2"), "{}", t.name());
        t.drop_table(&s, table);
    }
}

#[test]
fn read_only_sessions_refuse_to_load() {
    for t in targets_skipping(&MYSQL_FAMILY, SKIP_MYSQL) {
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
    for t in targets_skipping(&MYSQL_FAMILY, SKIP_MYSQL) {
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
