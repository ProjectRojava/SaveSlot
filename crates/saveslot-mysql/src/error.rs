//! What can go wrong talking to a MySQL or MariaDB server, typed by what the caller can do about it.

use saveslot_core::{ConnectErrorKind, CoreError, DbError};

/// `ER_QUERY_INTERRUPTED`: what the server answers a statement that `KILL QUERY` stopped.
const ER_QUERY_INTERRUPTED: u16 = 1317;
const ER_ACCESS_DENIED: u16 = 1045;
const ER_BAD_DB: u16 = 1049;
const ER_CON_COUNT: u16 = 1040;
const ER_SERVER_SHUTDOWN: u16 = 1053;
/// `KILL` of a connection that no longer exists.
pub(crate) const ER_NO_SUCH_THREAD: u16 = 1094;

#[derive(Debug, Clone, thiserror::Error)]
pub enum MySqlError {
    #[error("{kind:?}: {details}")]
    Connect {
        kind: ConnectErrorKind,
        details: String,
    },
    #[error("MySQL error {code} ({sqlstate}): {message}")]
    Server {
        code: u16,
        sqlstate: String,
        message: String,
    },
    /// The statement was stopped by `KILL QUERY` (error 1317).
    #[error("the statement was cancelled")]
    Cancelled,
    /// The connection was lost while a statement ran.
    #[error("the connection was lost: {0}")]
    Lost(String),
    /// A read-only profile must never connect without the server enforcing it.
    #[error("the server did not accept the read-only setting: {0}")]
    ReadOnlyNotApplied(String),
    /// Something the server sent that SaveSlot cannot read.
    #[error("unexpected server response: {0}")]
    Protocol(String),
    #[error("not supported yet: {0}")]
    Unsupported(String),
}

/// Sorts a TLS library's error text into a rejected certificate or a failed handshake.
fn classify_tls_text(text: &str) -> Option<ConnectErrorKind> {
    if text.contains("invalid peer certificate") {
        Some(ConnectErrorKind::TlsVerify(text.to_owned()))
    } else if text.contains("alert")
        || text.contains("handshake")
        || text.contains("peer is incompatible")
    {
        Some(ConnectErrorKind::TlsHandshake(text.to_owned()))
    } else {
        None
    }
}

impl MySqlError {
    /// An error from a running session: a stopped statement, a lost connection, or the server's own.
    pub(crate) fn from_driver(e: mysql_async::Error) -> Self {
        match e {
            mysql_async::Error::Server(se) if se.code == ER_QUERY_INTERRUPTED => Self::Cancelled,
            mysql_async::Error::Server(se) => Self::Server {
                code: se.code,
                sqlstate: se.state,
                message: se.message,
            },
            other if other.is_fatal() => Self::Lost(other.to_string()),
            other => Self::Protocol(other.to_string()),
        }
    }

    /// An error while opening a connection, sorted into the kinds the connection form words.
    pub(crate) fn from_connect(e: mysql_async::Error) -> Self {
        use mysql_async::{DriverError, IoError};
        let mut details = e.to_string();
        let kind = match &e {
            mysql_async::Error::Server(se) => match se.code {
                ER_ACCESS_DENIED => ConnectErrorKind::AuthFailed,
                ER_BAD_DB => ConnectErrorKind::DatabaseNotFound,
                ER_CON_COUNT => ConnectErrorKind::TooManyConnections,
                ER_SERVER_SHUTDOWN => ConnectErrorKind::ServerShuttingDown,
                _ => ConnectErrorKind::Other,
            },
            mysql_async::Error::Io(IoError::Io(io)) => match io.kind() {
                std::io::ErrorKind::ConnectionRefused => ConnectErrorKind::Refused,
                std::io::ErrorKind::TimedOut => ConnectErrorKind::Timeout,
                // The driver hands the TLS library's errors over as `io::Error`s that carry its
                // text: a certificate it rejects says `invalid peer certificate`, and the
                // handshake itself fails with an alert or an incompatibility.
                _ => classify_tls_text(&io.to_string()).unwrap_or(ConnectErrorKind::Other),
            },
            mysql_async::Error::Io(IoError::Tls(tls)) => {
                classify_tls_text(&tls.to_string()).unwrap_or(ConnectErrorKind::Other)
            }
            mysql_async::Error::Driver(DriverError::NoClientSslFlagFromServer) => {
                details = "the server does not offer TLS".into();
                ConnectErrorKind::TlsHandshake(details.clone())
            }
            mysql_async::Error::Driver(DriverError::UnknownAuthPlugin { name }) => {
                details = format!(
                    "the account uses the authentication plugin `{name}`, which is not supported by this client"
                );
                ConnectErrorKind::AuthFailed
            }
            mysql_async::Error::Driver(DriverError::CleartextPluginDisabled) => {
                details = "the account uses the authentication plugin `mysql_clear_password`, which sends the password unprotected and is not enabled".into();
                ConnectErrorKind::AuthFailed
            }
            mysql_async::Error::Driver(DriverError::MysqlOldPasswordDisabled) => {
                details = "the account uses the authentication plugin `mysql_old_password`, which is insecure and not supported".into();
                ConnectErrorKind::AuthFailed
            }
            _ => ConnectErrorKind::Other,
        };
        Self::Connect { kind, details }
    }

    /// The server's error code, when it sent one.
    pub fn code(&self) -> Option<u16> {
        match self {
            Self::Server { code, .. } => Some(*code),
            _ => None,
        }
    }
}

impl MySqlError {
    /// Like `CoreError::from`, and a syntax error also gets its place: the 1-based character
    /// offset into `statement`, the exact text that was sent to the server.
    pub fn into_core_for(self, statement: &str) -> CoreError {
        let position = match &self {
            MySqlError::Server { message, .. } => saveslot_core::error_position(message, statement)
                .and_then(|byte| statement.get(..byte))
                .and_then(|before| u32::try_from(before.chars().count() + 1).ok()),
            _ => None,
        };
        match CoreError::from(self) {
            CoreError::Db(mut db) => {
                db.position = position;
                CoreError::Db(db)
            }
            other => other,
        }
    }
}

impl From<MySqlError> for CoreError {
    fn from(e: MySqlError) -> Self {
        match e {
            MySqlError::Connect { kind, details } => CoreError::Connect { kind, details },
            MySqlError::Server {
                code,
                sqlstate,
                message,
            } => CoreError::Db(Box::new(DbError {
                sqlstate,
                severity: "ERROR".into(),
                message,
                detail: Some(format!("MySQL error {code}")),
                hint: None,
                position: None,
                context: None,
            })),
            MySqlError::Cancelled => CoreError::Cancelled,
            MySqlError::Lost(_) => CoreError::SessionClosed,
            MySqlError::ReadOnlyNotApplied(details) => CoreError::Connect {
                kind: ConnectErrorKind::Other,
                details: format!("the read-only setting could not be applied: {details}"),
            },
            MySqlError::Protocol(m) | MySqlError::Unsupported(m) => CoreError::Invalid(m),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(code: u16, state: &str) -> mysql_async::Error {
        mysql_async::Error::Server(mysql_async::ServerError {
            code,
            message: "m".into(),
            state: state.into(),
        })
    }

    #[test]
    fn an_interrupted_statement_is_a_cancel_not_an_error() {
        assert!(matches!(
            MySqlError::from_driver(server(1317, "70100")),
            MySqlError::Cancelled
        ));
        assert!(matches!(
            MySqlError::from_driver(server(1064, "42000")),
            MySqlError::Server { code: 1064, .. }
        ));
    }

    #[test]
    fn connect_errors_are_sorted_by_what_the_user_can_fix() {
        let kind = |e| match MySqlError::from_connect(e) {
            MySqlError::Connect { kind, .. } => kind,
            other => panic!("not a connect error: {other:?}"),
        };
        assert!(matches!(
            kind(server(1045, "28000")),
            ConnectErrorKind::AuthFailed
        ));
        assert!(matches!(
            kind(server(1049, "42000")),
            ConnectErrorKind::DatabaseNotFound
        ));
        assert!(matches!(
            kind(server(1040, "08004")),
            ConnectErrorKind::TooManyConnections
        ));
        let refused = mysql_async::Error::Io(mysql_async::IoError::Io(std::io::Error::from(
            std::io::ErrorKind::ConnectionRefused,
        )));
        assert!(matches!(kind(refused), ConnectErrorKind::Refused));
    }

    #[test]
    fn a_plugin_the_driver_lacks_is_named() {
        let e = mysql_async::Error::Driver(mysql_async::DriverError::UnknownAuthPlugin {
            name: "authentication_ldap_sasl_client".into(),
        });
        let MySqlError::Connect { kind, details } = MySqlError::from_connect(e) else {
            panic!("a connect error")
        };
        assert!(matches!(kind, ConnectErrorKind::AuthFailed));
        assert!(
            details.contains("authentication_ldap_sasl_client")
                && details.contains("not supported"),
            "{details}"
        );
    }

    #[test]
    fn a_rejected_certificate_is_told_apart_from_a_failed_handshake() {
        // The driver hands rustls errors over as `io::Error`s wrapping their text.
        let io = |text: &str| {
            mysql_async::Error::Io(mysql_async::IoError::Io(std::io::Error::other(
                text.to_owned(),
            )))
        };
        let kind = |e| match MySqlError::from_connect(e) {
            MySqlError::Connect { kind, .. } => kind,
            other => panic!("not a connect error: {other:?}"),
        };
        assert!(matches!(
            kind(io("invalid peer certificate: UnknownIssuer")),
            ConnectErrorKind::TlsVerify(_)
        ));
        assert!(matches!(
            kind(io("received fatal alert: HandshakeFailure")),
            ConnectErrorKind::TlsHandshake(_)
        ));
        assert!(matches!(kind(io("broken pipe")), ConnectErrorKind::Other));
    }

    #[test]
    fn a_server_without_tls_is_said_to_have_none() {
        let e = mysql_async::Error::Driver(mysql_async::DriverError::NoClientSslFlagFromServer);
        let MySqlError::Connect { kind, details } = MySqlError::from_connect(e) else {
            panic!("a connect error")
        };
        assert!(matches!(kind, ConnectErrorKind::TlsHandshake(_)));
        assert!(details.contains("does not offer TLS"), "{details}");
    }

    #[test]
    fn a_syntax_error_carries_a_one_based_character_position() {
        let near = |fragment: &str| MySqlError::Server {
            code: 1064,
            sqlstate: "42000".into(),
            message: format!(
                "You have an error in your SQL syntax; use near '{fragment}' at line 1"
            ),
        };
        // `FRO t` starts after nine characters ("SELECT é ") that take ten bytes.
        match near("FRO t").into_core_for("SELECT é FRO t") {
            CoreError::Db(db) => assert_eq!(db.position, Some(10)),
            other => panic!("not a database error: {other:?}"),
        }
        // An error without a place keeps none, and other errors pass through unchanged.
        let missing = MySqlError::Server {
            code: 1146,
            sqlstate: "42S02".into(),
            message: "Table 'a.b' doesn't exist".into(),
        };
        match missing.into_core_for("SELECT 1") {
            CoreError::Db(db) => assert_eq!(db.position, None),
            other => panic!("not a database error: {other:?}"),
        }
        assert!(matches!(
            MySqlError::Cancelled.into_core_for("SELECT 1"),
            CoreError::Cancelled
        ));
    }

    #[test]
    fn a_server_error_reaches_the_ui_with_sqlstate_and_code() {
        let core: CoreError = MySqlError::Server {
            code: 1792,
            sqlstate: "25006".into(),
            message: "read only".into(),
        }
        .into();
        match core {
            CoreError::Db(db) => {
                assert_eq!(db.sqlstate, "25006");
                assert_eq!(db.detail.as_deref(), Some("MySQL error 1792"));
            }
            other => panic!("not a database error: {other:?}"),
        }
    }
}
