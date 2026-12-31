//! Phase 12j (ADR-044): result columns say which table column they come from, so a query result
//! can be edited. Expressions have no origin; a join names both tables. PostgreSQL and CockroachDB
//! name the table by oid, which the session resolves; SQLite names it directly. Tables
//! `phase12_origin_a` and `phase12_origin_b`, dropped at the end.

use saveslot_conformance::{block_on, exec, ok, targets_skipping};
use saveslot_core::result_edit::{OriginTable, origin_columns, origin_table};
use saveslot_core::{ColumnOrigin, EngineKind, StatementOutcome};

#[test]
fn result_columns_carry_their_table_origin() {
    for t in targets_skipping(
        &[EngineKind::DuckDb],
        "DuckDB does not say which table column a result column comes from",
    ) {
        let s = t.connect();
        for table in ["phase12_origin_a", "phase12_origin_b"] {
            t.drop_table(&s, table);
        }
        for sql in [
            "CREATE TABLE phase12_origin_a (id INT PRIMARY KEY, email TEXT, note TEXT)",
            "CREATE TABLE phase12_origin_b (id INT PRIMARY KEY, a_id INT)",
            "INSERT INTO phase12_origin_a VALUES (1, 'x@y', 'n')",
            "INSERT INTO phase12_origin_b VALUES (5, 1)",
        ] {
            ok(&t, &exec(&s, sql), sql);
        }
        let origins = |sql: &str| -> Vec<Option<ColumnOrigin>> {
            match exec(&s, sql).outcome {
                StatementOutcome::Rows(rs) => rs.columns.iter().map(|c| c.origin.clone()).collect(),
                other => panic!("{}: {sql}: {other:?}", t.name()),
            }
        };

        // One table, with an expression: the expression has no origin.
        let o =
            origins("SELECT email, id, upper(note) AS shout FROM phase12_origin_a WHERE id = 1");
        assert!(o[2].is_none(), "{}: {o:?}", t.name());
        let table = origin_table(&o).unwrap_or_else(|e| panic!("{}: {e}", t.name()));
        let info = match &table {
            OriginTable::Oid(oid) => {
                assert_ne!(t.engine, EngineKind::Sqlite);
                Some(
                    block_on(s.origin_table(*oid))
                        .expect("origin table")
                        .unwrap_or_else(|| panic!("{}: oid {oid} not found", t.name())),
                )
            }
            OriginTable::Named { schema, table } => {
                // SQLite names the attached database; MySQL and MariaDB name the database the
                // table lives in, and carry both names on the wire (no OID to look up).
                let expected = match t.engine {
                    EngineKind::Sqlite => "main",
                    EngineKind::MySql | EngineKind::MariaDb => t.database(),
                    other => panic!("{other:?} names its origin tables by OID"),
                };
                assert_eq!(
                    (schema.as_str(), table.as_str()),
                    (expected, "phase12_origin_a")
                );
                None
            }
        };
        if let Some(i) = &info {
            assert_eq!(
                (i.schema.as_str(), i.table.as_str()),
                (t.schema(), "phase12_origin_a"),
                "{}",
                t.name()
            );
        }
        assert_eq!(
            origin_columns(&o, info.as_ref()),
            [Some("email".to_owned()), Some("id".to_owned()), None],
            "{}",
            t.name()
        );

        // A join names two tables.
        let j = origins(
            "SELECT a.id, a.email, b.id FROM phase12_origin_a a JOIN phase12_origin_b b ON b.a_id = a.id",
        );
        assert!(origin_table(&j).is_err(), "{}: {j:?}", t.name());
        // An aggregate comes from no table.
        assert!(origin_table(&origins("SELECT count(*) FROM phase12_origin_a")).is_err());

        for table in ["phase12_origin_a", "phase12_origin_b"] {
            t.drop_table(&s, table);
        }
    }
}
