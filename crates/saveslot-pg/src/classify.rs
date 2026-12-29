//! Map low-level connect errors to [`ConnectErrorKind`].

use std::error::Error;
use std::io;

use saveslot_core::{ConnectErrorKind, CoreError};

/// Classify an error from `tokio_postgres::connect` or the init queries.
pub fn classify(err: &(dyn Error + 'static)) -> ConnectErrorKind {
    classify_chain(err).unwrap_or(ConnectErrorKind::Other)
}

fn classify_chain(err: &(dyn Error + 'static)) -> Option<ConnectErrorKind> {
    // Server-reported errors: SQLSTATE decides.
    let mut cur: Option<&(dyn Error + 'static)> = Some(err);
    while let Some(e) = cur {
        if let Some(pg) = e.downcast_ref::<tokio_postgres::Error>()
            && let Some(db) = pg.as_db_error()
        {
            return Some(classify_sqlstate(db.code().code()));
        }
        // `tokio-postgres` has no type of its own for this answer to its TLS request.
        if e.to_string() == "server does not support TLS" {
            return Some(ConnectErrorKind::TlsNotOffered);
        }
        if let Some(r) = e.downcast_ref::<rustls::Error>() {
            let cause = r.to_string();
            return Some(match r {
                rustls::Error::InvalidCertificate(_) => ConnectErrorKind::TlsVerify(cause),
                _ => ConnectErrorKind::TlsHandshake(cause),
            });
        }
        if let Some(io) = e.downcast_ref::<io::Error>() {
            match io.kind() {
                io::ErrorKind::ConnectionRefused => return Some(ConnectErrorKind::Refused),
                io::ErrorKind::TimedOut => return Some(ConnectErrorKind::Timeout),
                _ => {}
            }
            // `io::Error::source()` skips the wrapped error itself, so look inside explicitly.
            if let Some(k) = io.get_ref().and_then(|inner| classify_chain(inner)) {
                return Some(k);
            }
            let msg = io.to_string().to_lowercase();
            if msg.contains("lookup address")
                || msg.contains("name or service not known")
                || msg.contains("no such host")
                || msg.contains("nodename nor servname")
                || msg.contains("temporary failure in name resolution")
                || msg.contains("no addresses")
            {
                return Some(ConnectErrorKind::Dns);
            }
            if msg.contains("tls")
                || msg.contains("handshake")
                || msg.contains("peer closed connection without sending tls close_notify")
            {
                // Not wrapped as rustls::Error: still a handshake problem.
                return Some(ConnectErrorKind::TlsHandshake(io.to_string()));
            }
        }
        cur = e.source();
    }
    None
}

pub fn classify_sqlstate(code: &str) -> ConnectErrorKind {
    match code {
        "28P01" | "28000" => ConnectErrorKind::AuthFailed,
        "3D000" => ConnectErrorKind::DatabaseNotFound,
        "53300" => ConnectErrorKind::TooManyConnections,
        "57P01" | "57P02" | "57P03" => ConnectErrorKind::ServerShuttingDown,
        _ => ConnectErrorKind::Other,
    }
}

/// Wrap an error as a classified [`CoreError::Connect`] with the full error chain as details.
pub fn connect_error(err: &(dyn Error + 'static)) -> CoreError {
    let mut details = err.to_string();
    let mut src = err.source();
    while let Some(s) = src {
        details.push_str(": ");
        details.push_str(&s.to_string());
        src = s.source();
    }
    CoreError::Connect {
        kind: classify(err),
        details,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn io_kinds() {
        assert_eq!(
            classify(&io::Error::from(io::ErrorKind::ConnectionRefused)),
            ConnectErrorKind::Refused
        );
        assert_eq!(
            classify(&io::Error::from(io::ErrorKind::TimedOut)),
            ConnectErrorKind::Timeout
        );
        let dns =
            io::Error::other("failed to lookup address information: Name or service not known");
        assert_eq!(classify(&dns), ConnectErrorKind::Dns);
        assert_eq!(classify(&io::Error::other("boom")), ConnectErrorKind::Other);
    }

    #[test]
    fn rustls_errors_are_found_through_io_wrapping() {
        let verify = io::Error::new(
            io::ErrorKind::InvalidData,
            rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer),
        );
        assert!(matches!(classify(&verify), ConnectErrorKind::TlsVerify(_)));
        let hs = io::Error::new(
            io::ErrorKind::InvalidData,
            rustls::Error::AlertReceived(rustls::AlertDescription::HandshakeFailure),
        );
        assert!(matches!(classify(&hs), ConnectErrorKind::TlsHandshake(_)));
    }

    #[test]
    fn sqlstates() {
        assert_eq!(classify_sqlstate("28P01"), ConnectErrorKind::AuthFailed);
        assert_eq!(
            classify_sqlstate("3D000"),
            ConnectErrorKind::DatabaseNotFound
        );
        assert_eq!(
            classify_sqlstate("53300"),
            ConnectErrorKind::TooManyConnections
        );
        assert_eq!(
            classify_sqlstate("57P03"),
            ConnectErrorKind::ServerShuttingDown
        );
        assert_eq!(classify_sqlstate("42P01"), ConnectErrorKind::Other);
    }

    #[test]
    fn details_include_the_chain() {
        let e = io::Error::new(io::ErrorKind::ConnectionRefused, "refused");
        match connect_error(&e) {
            CoreError::Connect { kind, details } => {
                assert_eq!(kind, ConnectErrorKind::Refused);
                assert!(details.contains("refused"));
            }
            other => panic!("{other:?}"),
        }
    }
}
