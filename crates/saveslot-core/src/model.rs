//! Plain data types shared by the driver, store and UI.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// Which server family a session talks to. Detected on connect from `version()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ServerFlavor {
    Postgres,
    Cockroach,
}

/// Environment tag shown as a colour on connections (none/dev/staging/prod).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EnvironmentTag {
    #[default]
    None,
    Dev,
    Staging,
    Prod,
}

/// A saved connection. Secrets are never stored here (they live in the OS keychain).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionProfile {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    pub flavor: Option<ServerFlavor>,
    pub environment: EnvironmentTag,
    pub read_only: bool,
}

/// Facts about a connected server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerInfo {
    pub flavor: ServerFlavor,
    /// Raw `version()` output.
    pub version_string: String,
    pub current_database: String,
}

/// A fully qualified object (table, view, ...).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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
    /// Origin table OID and column number, when the server provides them.
    pub origin: Option<(u32, i16)>,
}

/// One cell. Values are transported as server text; `Arc<str>` converts to GPUI's
/// `SharedString` without copying.
#[derive(Debug, Clone, PartialEq, Eq)]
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
