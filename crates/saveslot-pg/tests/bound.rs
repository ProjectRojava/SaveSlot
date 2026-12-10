//! Phase 11j: statements with bound values on PostgreSQL and CockroachDB (ADR-029): the server
//! decides each placeholder's type, results come back as text, and a hint stands in when the
//! server cannot tell.

mod common;

use saveslot_core::{Binds, ExecOptions, ExecResult, StatementOutcome};
use saveslot_pg::{DriverRuntime, SessionHandle};

fn run(
    s: &SessionHandle,
    sql: &str,
    values: &[Option<&str>],
    hints: &[Option<&str>],
) -> ExecResult {
    let binds = Binds {
        values: values.iter().map(|v| v.map(str::to_owned)).collect(),
        hints: hints.iter().map(|v| v.map(str::to_owned)).collect(),
    };
    common::block_on(s.execute_bound(sql, binds, ExecOptions::default())).unwrap()
}

fn cells(r: &ExecResult) -> Vec<Vec<String>> {
    match &r.outcome {
        StatementOutcome::Rows(rs) => rs
            .rows
            .iter()
            .map(|r| {
                r.iter()
                    .map(|c| c.as_str().unwrap_or("NULL").to_owned())
                    .collect()
            })
            .collect(),
        other => panic!("expected rows, got {other:?}"),
    }
}

fn each(f: impl Fn(&str, &SessionHandle)) {
    let rt = std::sync::Arc::new(DriverRuntime::with_defaults().unwrap());
    for (name, url) in [("pg", common::pg_url()), ("crdb", common::crdb_url())] {
        let Some(url) = url else {
            eprintln!("SKIP {name}: its SAVESLOT_TEST_*_URL is not set");
            continue;
        };
        let s = common::block_on(common::connect_url(&rt, &url)).unwrap();
        f(name, &s);
    }
}

#[test]
fn the_server_types_each_placeholder_and_results_come_back_as_text() {
    each(|n, s| {
        let sql = "SELECT $1 + 1 AS next, $2 AS flag, $3 AS day, $4 AS ids";
        let r = run(
            s,
            sql,
            &[Some("41"), Some("true"), Some("2024-02-29"), Some("{1,2}")],
            &[
                Some("bigint"),
                Some("boolean"),
                Some("date"),
                Some("bigint[]"),
            ],
        );
        // The placeholders have no column to take a type from, so the hints decide.
        assert_eq!(cells(&r), [["42", "true", "2024-02-29", "{1,2}"]], "{n}");
    });
}

#[test]
fn placeholders_take_the_type_of_the_column_they_meet() {
    each(|n, s| {
        let t = "phase11_bound_types";
        for sql in [
            format!("DROP TABLE IF EXISTS {t}"),
            format!("CREATE TABLE {t} (id INT PRIMARY KEY, at TIMESTAMPTZ, ok BOOL, tags TEXT[])"),
        ] {
            common::block_on(s.execute(&sql, ExecOptions::default())).unwrap();
        }
        let r = run(
            s,
            &format!("INSERT INTO {t} VALUES ($1, $2, $3, $4) RETURNING id, ok"),
            &[
                Some("7"),
                Some("2024-01-02 03:04:05+00"),
                Some("t"),
                Some("{a,b}"),
            ],
            &[],
        );
        assert_eq!(cells(&r), [["7", "true"]], "{n}");
        let r = run(
            s,
            &format!("SELECT tags FROM {t} WHERE id = $1 AND at >= $2"),
            &[Some("7"), Some("2024-01-01")],
            &[],
        );
        assert_eq!(cells(&r), [["{a,b}"]], "{n}");
        common::block_on(s.execute(&format!("DROP TABLE {t}"), ExecOptions::default())).unwrap();
    });
}

#[test]
fn a_result_with_two_columns_of_one_name_says_what_to_do() {
    each(|n, s| {
        let r = run(
            s,
            "SELECT $1::int AS a, $2::int AS a",
            &[Some("1"), Some("2")],
            &[],
        );
        let StatementOutcome::Error(e) = &r.outcome else {
            panic!("{n}: expected an error, got {:?}", r.outcome);
        };
        assert!(e.message.contains("AS"), "{n}: {}", e.message);
    });
}

#[test]
fn the_row_limit_applies_to_bound_statements() {
    each(|n, s| {
        let opts = ExecOptions {
            max_rows: Some(3),
            statement_timeout: None,
        };
        let binds = Binds {
            values: vec![Some("10".into())],
            hints: vec![Some("bigint".into())],
        };
        let r = common::block_on(s.execute_bound(
            "SELECT g FROM generate_series(1, $1) AS g",
            binds,
            opts,
        ))
        .unwrap();
        let StatementOutcome::Rows(rs) = &r.outcome else {
            panic!("{n}: {:?}", r.outcome);
        };
        assert_eq!((rs.rows.len(), rs.truncated), (3, true), "{n}");
    });
}
