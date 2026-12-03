//! Error types. `DbError` carries the full server diagnostic (SQLSTATE and friends).

use thiserror::Error;

/// Coarse classification of a failed connection attempt, used for friendly messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectErrorKind {
    DnsFailure,
    Refused,
    Timeout,
    Tls,
    Authentication,
    DatabaseNotFound,
    Other,
}

/// An error reported by the database server.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{message}")]
pub struct DbError {
    pub sqlstate: String,
    pub severity: String,
    pub message: String,
    pub detail: Option<String>,
    pub hint: Option<String>,
    /// 1-based character offset into the statement, if the server reported one.
    pub position: Option<u32>,
}

impl DbError {
    /// SQLSTATE `40001`: serialization failure (common on CockroachDB).
    pub fn is_retryable(&self) -> bool {
        self.sqlstate == "40001"
    }
}

#[derive(Debug, Clone, Error)]
pub enum CoreError {
    #[error("database error: {0}")]
    Db(Box<DbError>),
    #[error("connection failed ({kind:?}): {message}")]
    Connect {
        kind: ConnectErrorKind,
        message: String,
    },
    #[error("the session is closed")]
    SessionClosed,
    #[error("the request was cancelled")]
    Cancelled,
    #[error("invalid input: {0}")]
    Invalid(String),
}

impl From<DbError> for CoreError {
    fn from(e: DbError) -> Self {
        CoreError::Db(Box::new(e))
    }
}
