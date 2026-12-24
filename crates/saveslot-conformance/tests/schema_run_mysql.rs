//! Running a schema change on MySQL and MariaDB (phase 16h): DDL commits by itself, so a script
//! runs statement by statement and a failure part-way says how many statements took effect.

use saveslot_conformance::{MYSQL_FAMILY, Target, block_on, exec, ok, targets};
use saveslot_core::{Capabilities, SchemaError, SchemaStatement, partial_failure_notice};
use saveslot_pg::SessionHandle;

fn mysql_targets() -> Vec<Target> {
    targets()
        .into_iter()
        .filter(|t| MYSQL_FAMILY.contains(&t.engine))
        .collect()
}

fn statement(sql: &str) -> SchemaStatement {
    SchemaStatement::new(sql, "phase16h_run")
}

fn tables_present(t: &Target, s: &SessionHandle, names: &[&str]) -> Vec<bool> {
    names
        .iter()
        .map(|n| {
            let sql = format!(
                "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = DATABASE() \
                 AND table_name = '{n}'"
            );
            let r = exec(s, &sql);
            ok(t, &r, &sql);
            matches!(
                &r.outcome,
                saveslot_core::StatementOutcome::Rows(rs)
                    if rs.rows.first().and_then(|row| row.first()).is_some_and(|c| c.as_str() == Some("1"))
            )
        })
        .collect()
}

#[test]
fn a_failure_part_way_reports_the_statements_already_applied() {
    for t in mysql_targets() {
        let s = t.connect();
        for n in ["phase16h_run_a", "phase16h_run_b", "phase16h_run_c"] {
            ok(&t, &exec(&s, &format!("DROP TABLE IF EXISTS {n}")), "drop");
        }
        let script = vec![
            statement("CREATE TABLE phase16h_run_a (id INT PRIMARY KEY)"),
            statement("CREATE TABLE phase16h_run_b (id INT PRIMARY KEY)"),
            // A table that is not there: the third statement fails.
            statement("ALTER TABLE phase16h_run_missing ADD COLUMN x INT"),
            statement("CREATE TABLE phase16h_run_c (id INT PRIMARY KEY)"),
        ];
        let err = block_on(s.run_schema(script)).expect_err("the third statement fails");
        match &err {
            SchemaError::Db {
                statement, applied, ..
            } => {
                assert_eq!((*statement, *applied), (2, 2), "{}: {err}", t.name());
            }
            other => panic!("{}: {other}", t.name()),
        }
        assert_eq!(
            tables_present(
                &t,
                &s,
                &["phase16h_run_a", "phase16h_run_b", "phase16h_run_c"]
            ),
            [true, true, false],
            "{}",
            t.name()
        );
        for n in ["phase16h_run_a", "phase16h_run_b"] {
            ok(&t, &exec(&s, &format!("DROP TABLE IF EXISTS {n}")), "drop");
        }
    }
}

#[test]
fn a_script_that_works_runs_every_statement_in_order() {
    for t in mysql_targets() {
        let s = t.connect();
        ok(
            &t,
            &exec(&s, "DROP TABLE IF EXISTS phase16h_run_ok"),
            "drop",
        );
        let script = vec![
            statement("CREATE TABLE phase16h_run_ok (id INT PRIMARY KEY)"),
            statement("ALTER TABLE phase16h_run_ok ADD COLUMN note VARCHAR(10)"),
        ];
        let outcome =
            block_on(s.run_schema(script)).unwrap_or_else(|e| panic!("{}: {e}", t.name()));
        assert_eq!(outcome.statements, 2);
        ok(
            &t,
            &exec(&s, "SELECT id, note FROM phase16h_run_ok"),
            "the table has both columns",
        );
        ok(&t, &exec(&s, "DROP TABLE phase16h_run_ok"), "drop");
    }
}

#[test]
fn a_schema_change_on_mysql_is_never_all_or_nothing() {
    // `run_schema` decides this from the capabilities, so an atomic request cannot be made through
    // the public API; the refusal itself is `saveslot_mysql::refuse_atomic`'s unit test.
    for t in mysql_targets() {
        let s = t.connect();
        let caps = s.info().capabilities;
        assert!(
            !caps.contains(Capabilities::TRANSACTIONAL_DDL),
            "{}",
            t.name()
        );
        assert!(
            !saveslot_core::runs_in_one_transaction(&[statement("SELECT 1")], caps),
            "{}",
            t.name()
        );
    }
}

#[test]
fn a_transaction_that_is_open_is_not_committed_by_a_schema_change() {
    for t in mysql_targets() {
        let s = t.connect();
        ok(&t, &exec(&s, "START TRANSACTION"), "begin");
        let err = block_on(s.run_schema(vec![statement("CREATE TABLE phase16h_run_tx (id INT)")]))
            .expect_err("refused");
        assert!(
            matches!(err, SchemaError::Session(_)),
            "{}: {err}",
            t.name()
        );
        ok(&t, &exec(&s, "ROLLBACK"), "rollback");
    }
}

#[test]
fn a_statement_with_a_body_is_one_statement_to_the_server() {
    for t in mysql_targets() {
        let s = t.connect();
        ok(
            &t,
            &exec(&s, "DROP FUNCTION IF EXISTS phase16h_run_f"),
            "drop",
        );
        let body = "CREATE FUNCTION phase16h_run_f(n INT) RETURNS INT DETERMINISTIC\nBEGIN\n  DECLARE r INT;\n  SET r = n * 2;\n  RETURN r;\nEND";
        block_on(s.run_schema(vec![statement(body)]))
            .unwrap_or_else(|e| panic!("{}: {e}", t.name()));
        ok(
            &t,
            &exec(&s, "SELECT phase16h_run_f(2)"),
            "the function works",
        );
        ok(&t, &exec(&s, "DROP FUNCTION phase16h_run_f"), "drop");
    }
}

#[test]
fn the_preview_says_a_failure_leaves_earlier_statements_applied_when_ddl_is_not_transactional() {
    let two = [statement("A"), statement("B")];
    let notice = partial_failure_notice(&two, Capabilities::NONE).expect("a notice");
    assert!(notice.contains("those before it stay applied"), "{notice}");
    assert_eq!(
        partial_failure_notice(&two, Capabilities::TRANSACTIONAL_DDL),
        None
    );
    // One statement cannot stop half way.
    assert_eq!(partial_failure_notice(&two[..1], Capabilities::NONE), None);
}
