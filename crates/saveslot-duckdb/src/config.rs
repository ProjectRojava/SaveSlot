//! How a database is opened, and what keeps DuckDB from fetching or loading code (ADR-109 §6).

use duckdb::{AccessMode, Config, Connection};
use saveslot_core::{DbError, duckdb::statements};

/// Where DuckDB is told to look for extensions: a folder that does not exist.
const NOWHERE: &str = "/nonexistent/saveslot-has-no-extensions";

/// Settings that decide what may be loaded or reached. Every other one can still be changed.
const LOCKED: [&str; 4] = [
    "extension",
    "external_access",
    "allowed_",
    "lock_configuration",
];

pub(crate) fn config(read_only: bool) -> duckdb::Result<Config> {
    let mode = if read_only {
        AccessMode::ReadOnly
    } else {
        AccessMode::ReadWrite
    };
    Config::default()
        .enable_autoload_extension(false)?
        .with("allow_community_extensions", "false")?
        .with("allow_extension_repositories", "forbidden")?
        .access_mode(mode)
}

/// Run on a database before any session gets it. Turning automatic install off is not enough:
/// `INSTALL` and `LOAD` have to be shut as well, and the settings locked against being turned
/// back. Local files stay reachable, URLs and loading do not.
pub(crate) fn lock_down(conn: &Connection) -> duckdb::Result<()> {
    conn.execute_batch(&format!(
        "SET allowed_directories = [{}]; SET enable_external_access = false; \
         SET custom_extension_repository = '{NOWHERE}'; \
         SET autoinstall_extension_repository = '{NOWHERE}'",
        list(roots())
    ))?;
    let mut settings = conn.prepare("SELECT name FROM duckdb_settings()")?;
    let names = settings
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<duckdb::Result<Vec<_>>>()?;
    let open = names
        .into_iter()
        .filter(|name| !LOCKED.iter().any(|locked| name.contains(locked)));
    conn.execute_batch(&format!(
        "SET allowed_configs = [{}]; SET lock_configuration = true",
        list(open)
    ))
}

/// The items of a DuckDB list of strings.
fn list(items: impl IntoIterator<Item = String>) -> String {
    let quoted: Vec<String> = items
        .into_iter()
        .map(|item| format!("'{}'", item.replace('\'', "''")))
        .collect();
    quoted.join(", ")
}

/// Every drive. Windows is untried.
#[cfg(windows)]
fn roots() -> Vec<String> {
    ('A'..='Z').map(|drive| format!("{drive}:/")).collect()
}

#[cfg(not(windows))]
fn roots() -> Vec<String> {
    vec!["/".into()]
}

/// Why SaveSlot will not run `sql`, when it asks for code to be fetched or loaded. The settings
/// refuse it too; this says why in plain words.
pub(crate) fn refused(sql: &str) -> Option<DbError> {
    statements(sql)
        .iter()
        .any(|statement| statement.loads_code())
        .then(|| {
            error(
                "0A000",
                "SaveSlot does not let DuckDB download or load extensions. JSON, Parquet and \
                 time zones are built in.",
            )
        })
}

/// An error of SaveSlot's own, about a statement it does not hand to DuckDB.
pub(crate) fn error(sqlstate: &str, message: &str) -> DbError {
    DbError {
        sqlstate: sqlstate.into(),
        severity: "ERROR".into(),
        message: message.into(),
        detail: None,
        hint: None,
        position: None,
        context: None,
    }
}
