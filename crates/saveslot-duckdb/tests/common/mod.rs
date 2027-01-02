//! Shared by the engine tests. Everything they make is named `phase19_` and lives in a temporary
//! folder.

// Each test file is its own crate and uses some of these.
#![allow(dead_code)]

use std::path::Path;

use saveslot_core::{
    Cell, ConnectionProfile, CoreError, DuckDbOpenMode, DuckDbSettings, ResultSet,
};
use saveslot_duckdb::Engine;

pub fn profile(path: &Path, open_mode: DuckDbOpenMode) -> ConnectionProfile {
    let settings = DuckDbSettings {
        path: path.to_path_buf(),
        open_mode,
    };
    ConnectionProfile::duckdb("phase19", settings)
}

pub fn memory() -> ConnectionProfile {
    profile(Path::new(""), DuckDbOpenMode::Memory)
}

/// The statement's SQLSTATE and message when it is refused.
pub fn refusal(engine: &mut Engine, sql: &str) -> (String, String) {
    match run(engine, sql) {
        Err(CoreError::Db(e)) => (e.sqlstate, e.message),
        other => panic!("{sql:?} was not refused: {other:?}"),
    }
}

/// Fails unless `condition` holds in this session.
pub fn check(engine: &mut Engine, condition: &str) {
    let sql = format!("SELECT CASE WHEN {condition} THEN 1 ELSE error('not so') END");
    if let Err(e) = run(engine, &sql) {
        panic!("{condition}: {e}");
    }
}

/// Runs one statement for what it does, not for what it returns.
pub fn run(engine: &mut Engine, sql: &str) -> Result<(), CoreError> {
    engine.query(sql, 1).map(drop)
}

/// The result of a statement that must work.
pub fn rows(engine: &mut Engine, sql: &str) -> ResultSet {
    engine
        .query(sql, 10_000)
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
}

/// The rows as text, `None` for NULL.
pub fn text(result: &ResultSet) -> Vec<Vec<Option<&str>>> {
    let rows = result.rows.iter();
    rows.map(|row| row.iter().map(Cell::as_str).collect())
        .collect()
}

pub fn names(result: &ResultSet) -> Vec<&str> {
    result.columns.iter().map(|c| c.name.as_str()).collect()
}

/// Every type DuckDB has, with a value that is easy to get wrong.
pub const EVERY_TYPE: &[(&str, &str)] = &[
    ("BOOLEAN", "true"),
    ("TINYINT", "-128"),
    ("UTINYINT", "255"),
    ("SMALLINT", "-32768"),
    ("USMALLINT", "65535"),
    ("INTEGER", "-2147483648"),
    ("UINTEGER", "4294967295"),
    ("BIGINT", "-9223372036854775808"),
    ("UBIGINT", "18446744073709551615"),
    ("HUGEINT", "-170141183460469231731687303715884105728"),
    ("UHUGEINT", "340282366920938463463374607431768211455"),
    ("BIGNUM", "-123456789012345678901234567890123456789012345"),
    ("DECIMAL(38,10)", "1234567890123456789012345678.0123456789"),
    ("FLOAT", "3.4028235e38"),
    ("DOUBLE", "-0.0"),
    ("DOUBLE", "nan"),
    ("DOUBLE", "-inf"),
    ("DATE", "infinity"),
    ("DATE", "0044-03-15 (BC)"),
    ("TIME", "23:59:59.999999"),
    ("TIME_NS", "12:34:56.123456789"),
    ("TIMETZ", "12:34:56+05:30"),
    ("TIMESTAMP", "2026-01-31 12:34:56.123456"),
    ("TIMESTAMP", "-infinity"),
    ("TIMESTAMP_S", "2026-01-31 12:34:56"),
    ("TIMESTAMP_MS", "2026-01-31 12:34:56.123"),
    ("TIMESTAMP_NS", "2026-01-31 12:34:56.123456789"),
    ("TIMESTAMPTZ", "2026-01-31 12:34:56.123456+00"),
    ("INTERVAL", "-1 year 2 months -3 days 04:05:06.789"),
    ("ENUM('a', 'it''s')", "it's"),
    ("BIT", "010101"),
    ("UUID", "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11"),
    ("JSON", r#"{"a": [1, null]}"#),
    ("VARCHAR", "a'b\"c\\d\ne\u{e9}"),
    ("VARCHAR[]", r#"['a', 'it\'s', NULL, 'NULL', '', '{,}']"#),
    ("VARCHAR[2]", "[a, b]"),
    ("DOUBLE[]", "[nan, -inf, 1.5]"),
    (
        "STRUCT(a VARCHAR, \"b c\" INTEGER[])",
        "{'a': 'x, y', 'b c': [1, NULL]}",
    ),
    ("MAP(VARCHAR, VARCHAR)", "{'k=1'=v, '}'=''}"),
    ("BLOB[]", r"['\x00\xFFab']"),
    ("GEOMETRY", "POINT (1 2)"),
    ("UNION(n INTEGER, s VARCHAR)", "x, y"),
];
