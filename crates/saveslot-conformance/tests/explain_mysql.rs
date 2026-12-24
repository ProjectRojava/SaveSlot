//! Explain and Explain Analyze on MySQL and MariaDB (16j): the statements run, their answers
//! parse, a measured write is undone, and a write that could not be undone is refused.

use saveslot_conformance::{MYSQL_FAMILY, Target, block_on, exec, ok, targets};
use saveslot_core::plan::{
    ExplainOn, ExplainPlan, Plan, explain_request, parse_rows, transactional_check_sql,
};
use saveslot_core::{Capabilities, Cell, GuardClass};
use saveslot_pg::SessionHandle;

fn query(s: &SessionHandle, sql: &str, params: Vec<String>) -> Vec<Vec<Cell>> {
    block_on(s.query_params(sql, params))
        .unwrap_or_else(|e| panic!("`{sql}` failed: {e}"))
        .rows
        .clone()
}

fn transactional(s: &SessionHandle, table: &str) -> bool {
    let (sql, params) = transactional_check_sql(&[(None, table.to_owned())]).expect("a table");
    query(s, &sql, params)
        .iter()
        .all(|r| r.first().and_then(Cell::as_str) == Some("1"))
}

fn request(
    t: &Target,
    s: &SessionHandle,
    sql: &str,
    class: GuardClass,
    analyze: bool,
    transactional: bool,
) -> Result<ExplainPlan, saveslot_core::plan::ExplainRefusal> {
    explain_request(
        sql,
        class,
        analyze,
        &ExplainOn {
            engine: t.engine,
            caps: t.engine.capabilities(),
            server_version: &s.info().server_version,
            in_transaction: s.tx_status().is_open(),
            read_only: false,
            transactional,
        },
    )
}

/// Runs the request as the app does and parses the answer.
fn explain(t: &Target, s: &SessionHandle, r: &ExplainPlan) -> Plan {
    for sql in &r.before {
        ok(t, &exec(s, sql), sql);
    }
    let rs = block_on(s.query(&r.explain, 10_000));
    for sql in &r.after {
        ok(t, &exec(s, sql), sql);
    }
    let rs = rs.unwrap_or_else(|e| panic!("{}: `{}` failed: {e}", t.name(), r.explain));
    let rows: Vec<Vec<Option<&str>>> = rs
        .rows
        .iter()
        .map(|r| r.iter().map(Cell::as_str).collect())
        .collect();
    parse_rows(t.engine, &rows)
}

#[test]
fn plans_parse_and_a_measured_write_leaves_the_data_alone() {
    for t in targets() {
        if !MYSQL_FAMILY.contains(&t.engine) {
            continue;
        }
        assert!(
            t.engine
                .capabilities()
                .contains(Capabilities::TABLE_OPTIONS)
        );
        let s = t.connect();
        for sql in [
            "DROP VIEW IF EXISTS phase16j_v",
            "DROP TABLE IF EXISTS phase16j_t, phase16j_m",
            "CREATE TABLE phase16j_t (id int primary key, n int) ENGINE=InnoDB",
            "CREATE TABLE phase16j_m (id int primary key, n int) ENGINE=MyISAM",
            "INSERT INTO phase16j_t VALUES (1, 1), (2, 2), (3, 3)",
            "INSERT INTO phase16j_m VALUES (1, 1)",
            "CREATE VIEW phase16j_v AS SELECT * FROM phase16j_t",
        ] {
            ok(&t, &exec(&s, sql), sql);
        }
        let checksum = || format!("{:?}", query(&s, "CHECKSUM TABLE phase16j_t", vec![]));

        let select = "SELECT * FROM phase16j_t WHERE n > 1";
        for analyze in [false, true] {
            let r = request(&t, &s, select, GuardClass::Read, analyze, true).expect("a read");
            let plan = explain(&t, &s, &r);
            assert_eq!(plan.analyzed, analyze, "{}: {}", t.name(), plan.raw);
            assert!(
                plan.nodes()
                    .iter()
                    .any(|n| n.relation.as_deref() == Some("phase16j_t")),
                "{}: {}",
                t.name(),
                plan.raw
            );
        }

        assert!(transactional(&s, "phase16j_t"), "{}", t.name());
        for other in ["phase16j_m", "phase16j_v", "phase16j_missing"] {
            assert!(!transactional(&s, other), "{}: {other}", t.name());
        }
        let myisam = "UPDATE phase16j_m SET n = n + 1";
        let refused = request(
            &t,
            &s,
            myisam,
            GuardClass::WriteUnbounded,
            true,
            transactional(&s, "phase16j_m"),
        );
        assert!(refused.is_err(), "{}", t.name());

        let before = checksum();
        let update = "UPDATE phase16j_t SET n = n + 10 WHERE id < 3";
        for in_transaction in [false, true] {
            if in_transaction {
                ok(&t, &exec(&s, "BEGIN"), "BEGIN");
                let sql = "INSERT INTO phase16j_t VALUES (4, 4)";
                ok(&t, &exec(&s, sql), sql);
            }
            let inside = checksum();
            let r = request(&t, &s, update, GuardClass::WriteBounded, true, true)
                .expect("a bounded write");
            assert!(r.wrapped);
            let plan = explain(&t, &s, &r);
            assert!(!plan.raw.is_empty());
            assert_eq!(checksum(), inside, "{}: undone", t.name());
            if in_transaction {
                assert!(s.tx_status().is_open(), "the user's transaction stays");
                ok(&t, &exec(&s, "ROLLBACK"), "ROLLBACK");
            }
        }
        assert_eq!(checksum(), before, "{}", t.name());
        for sql in ["DROP VIEW phase16j_v", "DROP TABLE phase16j_t, phase16j_m"] {
            ok(&t, &exec(&s, sql), sql);
        }
    }
}
