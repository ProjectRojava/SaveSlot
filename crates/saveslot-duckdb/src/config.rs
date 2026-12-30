//! How a database is opened.

use duckdb::{AccessMode, Config};

/// Nothing is ever downloaded: neither on request by a statement's needs nor at open (ADR-109 §6).
pub(crate) fn config(read_only: bool) -> duckdb::Result<Config> {
    let mode = if read_only {
        AccessMode::ReadOnly
    } else {
        AccessMode::ReadWrite
    };
    Config::default()
        .enable_autoload_extension(false)?
        .access_mode(mode)
}
