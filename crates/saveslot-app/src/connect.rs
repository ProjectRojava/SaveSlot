//! Presentation helpers for connect results.

use std::time::Duration;

use saveslot_core::{
    Capabilities, ConnectErrorKind, CoreError, ServerFlavor, ServerInfo, TlsState,
};

pub fn tls_label(t: TlsState) -> &'static str {
    match t {
        TlsState::Off => "no TLS",
        TlsState::Unverified => "TLS (not verified)",
        TlsState::Verified => "TLS verified",
    }
}

/// `CockroachDB v26.4.0 · TLS verified · 120 ms`; a local file has no TLS part.
pub fn success_summary(info: &ServerInfo, elapsed: Duration) -> String {
    let tls = if info.capabilities.contains(Capabilities::NETWORK) {
        format!(" · {}", tls_label(info.tls))
    } else {
        String::new()
    };
    format!(
        "{} {}{tls} · {} ms",
        info.engine.display_name(),
        info.server_version,
        elapsed.as_millis()
    )
}

/// (title, hint, details) for a failed connect.
pub fn describe_failure(
    err: &CoreError,
    expected: Option<ServerFlavor>,
) -> (String, String, String) {
    match err {
        CoreError::Connect { kind, details } => (
            kind.title().to_owned(),
            kind.hint(expected),
            details.clone(),
        ),
        CoreError::Db(e) => (
            "Server error".to_owned(),
            e.hint.clone().unwrap_or_default(),
            e.message.clone(),
        ),
        CoreError::Invalid(m) => (
            "Invalid connection settings".to_owned(),
            m.clone(),
            String::new(),
        ),
        CoreError::Timeout => (
            "Timed out".to_owned(),
            "The request took too long.".to_owned(),
            String::new(),
        ),
        CoreError::Cancelled => ("Cancelled".to_owned(), String::new(), String::new()),
        CoreError::SessionClosed => (
            ConnectErrorKind::Other.title().to_owned(),
            "The connection was closed.".to_owned(),
            String::new(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use saveslot_core::EngineKind;

    fn info(engine: EngineKind, tls: TlsState) -> ServerInfo {
        ServerInfo {
            engine,
            capabilities: engine.capabilities(),
            version_string: String::new(),
            server_version: "v26.4.0".into(),
            current_user: "root".into(),
            current_database: "defaultdb".into(),
            tls,
            read_only: false,
            mysql: None,
        }
    }

    #[test]
    fn summary_matches_the_spec_format() {
        assert_eq!(
            success_summary(
                &info(EngineKind::Cockroach, TlsState::Verified),
                Duration::from_millis(120)
            ),
            "CockroachDB v26.4.0 · TLS verified · 120 ms"
        );
        assert_eq!(
            success_summary(
                &info(EngineKind::Sqlite, TlsState::Off),
                Duration::from_millis(3)
            ),
            "SQLite v26.4.0 · 3 ms"
        );
    }

    #[test]
    fn a_server_without_tls_is_named_in_the_headline() {
        let e = CoreError::Connect {
            kind: ConnectErrorKind::TlsNotOffered,
            details: String::new(),
        };
        let (title, hint, _) = describe_failure(&e, None);
        assert_eq!(title, "The server does not offer TLS");
        assert!(hint.contains("not be encrypted"), "{hint}");
    }

    #[test]
    fn failures_have_titles_and_hints() {
        let e = CoreError::Connect {
            kind: ConnectErrorKind::TlsVerify("UnknownIssuer".into()),
            details: "x".into(),
        };
        let (title, hint, details) = describe_failure(&e, None);
        assert_eq!(title, "Certificate not trusted");
        assert!(hint.contains("CockroachDB Cloud") && hint.contains("CA file"));
        assert_eq!(details, "x");
        let e = CoreError::Connect {
            kind: ConnectErrorKind::AuthFailed,
            details: String::new(),
        };
        assert!(
            describe_failure(&e, Some(ServerFlavor::Cockroach))
                .1
                .contains("insecure")
        );
        assert!(
            !describe_failure(&e, Some(ServerFlavor::Postgres))
                .1
                .contains("insecure")
        );
    }
}
