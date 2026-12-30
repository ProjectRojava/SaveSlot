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
