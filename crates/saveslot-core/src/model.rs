//! Plain data types shared by the driver, store and UI.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// PostgreSQL-wire family a profile expects (informational, for error hints). Sessions report
/// the detected [`EngineKind`](crate::EngineKind) instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServerFlavor {
    Postgres,
    Cockroach,
}

impl ServerFlavor {
    pub fn engine(self) -> crate::EngineKind {
        match self {
            ServerFlavor::Postgres => crate::EngineKind::Postgres,
            ServerFlavor::Cockroach => crate::EngineKind::Cockroach,
        }
    }
}

/// Facts about a connected server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerInfo {
    /// The engine actually connected to (CockroachDB is detected from `version()`).
    pub engine: crate::EngineKind,
    /// What the engine supports: the UI branches on these, never on `engine`.
    pub capabilities: crate::Capabilities,
    /// Raw `version()` output.
    pub version_string: String,
    /// Short version, e.g. `18.7` or `v26.4.0`.
    pub server_version: String,
    pub current_user: String,
    pub current_database: String,
    /// Whether the connection is encrypted, and whether the chain was verified.
    pub tls: TlsState,
    pub read_only: bool,
    /// MySQL and MariaDB only: what parsing and quoting depend on (ADR-083).
    pub mysql: Option<crate::mysql::MySqlServerInfo>,
}

impl ServerInfo {
    /// The dialect of this session: a MySQL-family one follows the session's `sql_mode`, so a
    /// literal written for the copyable script reads back the same on the server.
    pub fn dialect(&self) -> &'static dyn crate::Dialect {
        match &self.mysql {
            Some(my) => crate::dialect_for_server(self.engine, &my.sql_mode),
            None => crate::dialect_for(self.engine),
        }
    }
}

impl ServerInfo {
    /// How this session's SQL text is read: the lexer's dialect, with a MySQL-family server's
    /// `sql_mode` and version.
    pub fn sql_dialect(&self) -> crate::script::SqlDialect {
        crate::script::sql_dialect_for(
            self.engine,
            self.mysql.as_ref(),
            crate::mysql::version_number(&self.server_version),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsState {
    Off,
    /// Encrypted without certificate verification.
    Unverified,
    /// Chain verified (and hostname, for `verify-full`).
    Verified,
}

/// A fully qualified object (table, view, ...).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ObjectRef {
    pub database: String,
    pub schema: String,
    pub name: String,
}

/// Column description from a prepared statement or catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnMeta {
    pub name: String,
    /// Type OID as reported by the server.
    pub type_oid: u32,
    /// Display name of the type, if known.
    pub type_name: Option<String>,
    /// The table column the value comes from, when the server says (Phase 12j).
    pub origin: Option<ColumnOrigin>,
}

/// Where a result column comes from: PostgreSQL and CockroachDB name the table by OID and the
/// column by number (the row description); SQLite names both.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ColumnOrigin {
    Oid {
        table: u32,
        column: i16,
    },
    Named {
        schema: String,
        table: String,
        column: String,
    },
}

/// One cell. Values are transported as server text; `Arc<str>` converts to GPUI's
/// `SharedString` without copying.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Cell {
    Null,
    Text(Arc<str>),
}

impl Cell {
    pub fn text(s: impl Into<Arc<str>>) -> Self {
        Cell::Text(s.into())
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Cell::Null => None,
            Cell::Text(s) => Some(s),
        }
    }
}

/// Rows returned by a query. Shared between the driver and UI behind an `Arc`.
///
/// `truncated` is set when the row limit stopped the fetch early.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResultSet {
    pub columns: Vec<ColumnMeta>,
    pub rows: Vec<Vec<Cell>>,
    pub truncated: bool,
    /// Command tag for non-row statements, e.g. `INSERT 0 1`.
    pub command_tag: Option<String>,
}
