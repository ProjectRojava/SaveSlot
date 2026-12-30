//! Shared by the engine tests. Everything they make is named `phase19_` and lives in a temporary
//! folder.

use std::path::Path;

use saveslot_core::{ConnectionProfile, CoreError, DuckDbOpenMode, DuckDbSettings};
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
    match engine.run(sql) {
        Err(CoreError::Db(e)) => (e.sqlstate, e.message),
        other => panic!("{sql:?} was not refused: {other:?}"),
    }
}

/// Fails unless `condition` holds in this session.
pub fn check(engine: &mut Engine, condition: &str) {
    let sql = format!("SELECT CASE WHEN {condition} THEN 1 ELSE error('not so') END");
    if let Err(e) = engine.run(&sql) {
        panic!("{condition}: {e}");
    }
}
