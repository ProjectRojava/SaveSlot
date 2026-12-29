//! Error types. `DbError` carries the full server diagnostic (SQLSTATE and friends).

use thiserror::Error;

use crate::model::ServerFlavor;

/// Classification of a failed connection attempt, used for friendly messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectErrorKind {
    Dns,
    Refused,
    Timeout,
    TlsHandshake(String),
    TlsVerify(String),
    /// TLS is required and the server has none.
    TlsNotOffered,
    AuthFailed,
    DatabaseNotFound,
    TooManyConnections,
    ServerShuttingDown,
    /// The proxy (SOCKS5 / HTTP CONNECT) failed: unreachable, refused, wrong credentials.
    Proxy,
    Other,
}

impl ConnectErrorKind {
    /// Short human title.
    pub fn title(&self) -> &'static str {
        match self {
            ConnectErrorKind::Dns => "Host not found",
            ConnectErrorKind::Refused => "Connection refused",
            ConnectErrorKind::Timeout => "Connection timed out",
            ConnectErrorKind::TlsHandshake(_) => "TLS handshake failed",
            ConnectErrorKind::TlsVerify(_) => "Certificate not trusted",
            ConnectErrorKind::TlsNotOffered => "The server does not offer TLS",
            ConnectErrorKind::AuthFailed => "Authentication failed",
            ConnectErrorKind::DatabaseNotFound => "Database not found",
            ConnectErrorKind::TooManyConnections => "Too many connections",
            ConnectErrorKind::ServerShuttingDown => "Server is shutting down",
            ConnectErrorKind::Proxy => "Proxy problem",
            ConnectErrorKind::Other => "Could not connect",
        }
    }

    /// A friendly explanation with a next step. `flavor` is the profile's expected flavor, if known.
    pub fn hint(&self, flavor: Option<ServerFlavor>) -> String {
        match self {
            ConnectErrorKind::Dns => {
                "The host name could not be resolved. Check the spelling and your network.".into()
            }
            ConnectErrorKind::Refused => {
                "Nothing is listening on that host and port. Check that the server is running and the port is right.".into()
            }
            ConnectErrorKind::Timeout => {
                "The server did not answer in time. Check the host, firewall and VPN, or raise the connect timeout.".into()
            }
            ConnectErrorKind::TlsHandshake(c) => format!(
                "The TLS handshake failed ({c}). The server may not support TLS, or it requires a client certificate."
            ),
            ConnectErrorKind::TlsVerify(c) => format!(
                "The server certificate is not trusted ({c}). If you use CockroachDB Cloud, download the CA cert and set it under TLS → CA file."
            ),
            ConnectErrorKind::TlsNotOffered => "This connection requires TLS. Turn TLS on at the server, or choose a less strict TLS mode for this connection, which would then not be encrypted.".into(),
            ConnectErrorKind::AuthFailed => match flavor {
                Some(ServerFlavor::Cockroach) => "Wrong user or password. Note that insecure CockroachDB clusters do not accept passwords: use no password and TLS mode `disable`.".into(),
                _ => "Wrong user name or password.".into(),
            },
            ConnectErrorKind::DatabaseNotFound => {
                "The server is reachable but that database does not exist. Check the database name.".into()
            }
            ConnectErrorKind::TooManyConnections => {
                "The server has no free connection slots. Close other clients or raise max_connections.".into()
            }
            ConnectErrorKind::ServerShuttingDown => {
                "The server is starting up or shutting down. Try again in a moment.".into()
            }
            ConnectErrorKind::Proxy => "The connection goes through a proxy and the proxy could not set it up. Check the proxy address, its credentials and that it is allowed to reach the database.".into(),
            ConnectErrorKind::Other => "See the details for the underlying error.".into(),
        }
    }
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
    /// The server's `CONTEXT` / `WHERE` line (e.g. the PL/pgSQL call stack).
    pub context: Option<String>,
}

impl DbError {
    /// SQLSTATE `40001`: serialization failure (common on CockroachDB).
    pub fn is_retryable(&self) -> bool {
        self.sqlstate == "40001"
    }

    /// The error for an object that was dropped after a catalog query listed it and before a
    /// function such as `pg_get_indexdef` looked it up (ADR-095): an internal error on PostgreSQL,
    /// "undefined function" on CockroachDB. Neither server translates these texts.
    pub fn is_dropped_meanwhile(&self) -> bool {
        match self.sqlstate.as_str() {
            "XX000" => [
                "could not open relation with OID ",
                "cache lookup failed for ",
            ]
            .iter()
            .any(|start| self.message.starts_with(start)),
            "42883" => self.message.ends_with(" is being dropped"),
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Error)]
pub enum CoreError {
    #[error("database error: {0}")]
    Db(Box<DbError>),
    /// `details` holds the raw underlying error chain for the "details" expander.
    #[error("{}: {details}", kind.title())]
    Connect {
        kind: ConnectErrorKind,
        details: String,
    },
    #[error("the session is closed")]
    SessionClosed,
    #[error("the request was cancelled")]
    Cancelled,
    #[error("the request timed out")]
    Timeout,
    #[error("invalid input: {0}")]
    Invalid(String),
}

impl From<DbError> for CoreError {
    fn from(e: DbError) -> Self {
        CoreError::Db(Box::new(e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db(sqlstate: &str, message: &str) -> DbError {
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

    #[test]
    fn only_an_object_that_vanished_counts_as_dropped_meanwhile() {
        for (sqlstate, text) in [
            ("XX000", "could not open relation with OID 112123"),
            ("XX000", "cache lookup failed for index 16390"),
            ("42883", "function \"f\" is being dropped"),
        ] {
            assert!(db(sqlstate, text).is_dropped_meanwhile(), "{text}");
        }
        assert!(!db("XX000", "tuple concurrently updated").is_dropped_meanwhile());
        assert!(!db("42883", "unknown function: f()").is_dropped_meanwhile());
        assert!(!db("42P01", "relation \"t\" does not exist").is_dropped_meanwhile());
    }
}
