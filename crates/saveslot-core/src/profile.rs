//! Connection profiles: model, validation and `postgres://` URL parse/format.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

use crate::error::CoreError;
use crate::model::ServerFlavor;

pub const DEFAULT_PG_PORT: u16 = 5432;
/// Port hint shown for CockroachDB.
pub const DEFAULT_CRDB_PORT: u16 = 26257;

/// Environment colour tag.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "rgb", rename_all = "lowercase")]
pub enum EnvTag {
    #[default]
    None,
    Dev,
    Staging,
    Prod,
    Custom([u8; 3]),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AuthMethod {
    /// Password (kept in the keychain).
    #[default]
    Password,
    /// Client certificate (CockroachDB `--certs-dir` style).
    Cert,
    None,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TlsMode {
    Disable,
    #[default]
    Prefer,
    Require,
    VerifyCa,
    VerifyFull,
}

impl TlsMode {
    pub const ALL: [TlsMode; 5] = [
        TlsMode::Disable,
        TlsMode::Prefer,
        TlsMode::Require,
        TlsMode::VerifyCa,
        TlsMode::VerifyFull,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            TlsMode::Disable => "disable",
            TlsMode::Prefer => "prefer",
            TlsMode::Require => "require",
            TlsMode::VerifyCa => "verify-ca",
            TlsMode::VerifyFull => "verify-full",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "disable" => TlsMode::Disable,
            // libpq's "allow" is closest to prefer for our purposes.
            "prefer" | "allow" => TlsMode::Prefer,
            "require" => TlsMode::Require,
            "verify-ca" => TlsMode::VerifyCa,
            "verify-full" => TlsMode::VerifyFull,
            _ => return None,
        })
    }

    pub fn verifies(self) -> bool {
        matches!(self, TlsMode::VerifyCa | TlsMode::VerifyFull)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TlsConfig {
    pub mode: TlsMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_cert: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_key: Option<PathBuf>,
}

/// Keys in `ConnectionProfile::options` that SaveSlot itself sets for one connection attempt from the
/// user's settings. They are never persisted and are not sent to the server as connection options.
pub const OPT_TIMEZONE: &str = "saveslot.timezone";
pub const OPT_STATEMENT_TIMEOUT_MS: &str = "saveslot.statement_timeout_ms";

/// A saved connection. Secrets are never stored here (they live in the OS keychain).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionProfile {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub color: EnvTag,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    #[serde(default)]
    pub auth: AuthMethod,
    #[serde(default)]
    pub tls: TlsConfig,
    #[serde(default)]
    pub read_only: bool,
    /// Seconds.
    #[serde(default = "default_timeout")]
    pub connect_timeout: u64,
    /// Extra connection parameters, e.g. `options = "--cluster=foo"` for CRDB Serverless routing.
    #[serde(default)]
    pub options: BTreeMap<String, String>,
    /// Informational only.
    #[serde(default)]
    pub expected_flavor: Option<ServerFlavor>,
}

fn default_timeout() -> u64 {
    10
}

/// Query parameters that carry secrets (`sslpassword`, `passfile`, tokens, …): dropped, never stored.
fn is_secret_key(k: &str) -> bool {
    let k = k.to_ascii_lowercase();
    [
        "password", "passfile", "secret", "token", "apikey", "api_key",
    ]
    .iter()
    .any(|s| k.contains(s))
}

impl ConnectionProfile {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            color: EnvTag::None,
            host: "localhost".into(),
            port: DEFAULT_PG_PORT,
            database: "postgres".into(),
            user: "postgres".into(),
            auth: AuthMethod::Password,
            tls: TlsConfig::default(),
            read_only: false,
            connect_timeout: default_timeout(),
            options: BTreeMap::new(),
            expected_flavor: None,
        }
    }

    pub fn connect_timeout(&self) -> Duration {
        Duration::from_secs(self.connect_timeout.max(1))
    }

    /// `user@host:port/db`
    pub fn summary(&self) -> String {
        format!(
            "{}@{}:{}/{}",
            self.user, self.host, self.port, self.database
        )
    }

    pub fn is_local(&self) -> bool {
        matches!(self.host.as_str(), "localhost" | "127.0.0.1" | "::1")
    }

    /// Validate the profile. Checks that files exist when TLS needs them.
    pub fn validate(&self) -> Result<(), CoreError> {
        let bad = |m: &str| Err(CoreError::Invalid(m.to_owned()));
        if self.name.trim().is_empty() {
            return bad("name must not be empty");
        }
        if self.host.trim().is_empty() {
            return bad("host must not be empty");
        }
        if self.user.trim().is_empty() {
            return bad("user must not be empty");
        }
        if self.port == 0 {
            return bad("port must be between 1 and 65535");
        }
        for (label, path) in [
            ("CA file", &self.tls.ca_path),
            ("client certificate", &self.tls.client_cert),
            ("client key", &self.tls.client_key),
        ] {
            if let Some(p) = path
                && self.tls.mode != TlsMode::Disable
                && !p.is_file()
            {
                return Err(CoreError::Invalid(format!(
                    "{label} not found: {}",
                    p.display()
                )));
            }
        }
        if self.tls.client_cert.is_some() != self.tls.client_key.is_some() {
            return bad("client certificate and client key must be set together");
        }
        if self.auth == AuthMethod::Cert
            && (self.tls.client_cert.is_none() || self.tls.mode == TlsMode::Disable)
        {
            return bad("certificate authentication needs TLS and a client certificate + key");
        }
        Ok(())
    }

    /// Parse a `postgres://` / `postgresql://` URL. The password (if any) is returned separately
    /// so the caller can put it in the keychain, never in the profile.
    pub fn from_url(url: &str) -> Result<(Self, Option<String>), CoreError> {
        let u =
            Url::parse(url.trim()).map_err(|e| CoreError::Invalid(format!("invalid URL: {e}")))?;
        if !matches!(u.scheme(), "postgres" | "postgresql" | "cockroachdb") {
            return Err(CoreError::Invalid(
                "URL must start with postgres:// or postgresql://".into(),
            ));
        }
        let dec = |s: &str| percent_decode_str(s).decode_utf8_lossy().into_owned();
        let host = u
            .host_str()
            .map(|h| h.trim_matches(['[', ']']).to_owned())
            .unwrap_or_default();
        let mut p = ConnectionProfile::new(host.clone());
        p.host = if host.is_empty() {
            "localhost".into()
        } else {
            host
        };
        p.port = u.port().unwrap_or(DEFAULT_PG_PORT);
        let path = dec(u.path().trim_start_matches('/'));
        if !path.is_empty() {
            p.database = path;
        }
        if !u.username().is_empty() {
            p.user = dec(u.username());
        }
        let mut password = u.password().map(dec);
        // libpq default is `prefer`.
        p.tls.mode = TlsMode::Prefer;
        for (k, v) in u.query_pairs() {
            let v = v.into_owned();
            match k.as_ref() {
                "sslmode" => {
                    p.tls.mode = TlsMode::parse(&v)
                        .ok_or_else(|| CoreError::Invalid(format!("unsupported sslmode `{v}`")))?
                }
                "sslrootcert" => p.tls.ca_path = Some(PathBuf::from(v)),
                "sslcert" => p.tls.client_cert = Some(PathBuf::from(v)),
                "sslkey" => p.tls.client_key = Some(PathBuf::from(v)),
                "connect_timeout" => {
                    if let Ok(n) = v.parse() {
                        p.connect_timeout = n;
                    }
                }
                // libpq also accepts the password as a query parameter. It must never end up in
                // `options`, which is saved to `connections.toml`.
                "password" => {
                    if password.is_none() && !v.is_empty() {
                        password = Some(v);
                    }
                }
                other if is_secret_key(other) => {}
                _ => {
                    p.options.insert(k.into_owned(), v);
                }
            }
        }
        p.auth = if password.is_some() {
            AuthMethod::Password
        } else {
            AuthMethod::None
        };
        if p.tls.client_cert.is_some() && password.is_none() {
            p.auth = AuthMethod::Cert;
        }
        if p.port == DEFAULT_CRDB_PORT {
            p.expected_flavor = Some(ServerFlavor::Cockroach);
        }
        Ok((p, password))
    }

    /// Format as a URL. Never includes a password.
    pub fn to_url(&self) -> String {
        const KEEP: &AsciiSet = &NON_ALPHANUMERIC
            .remove(b'-')
            .remove(b'_')
            .remove(b'.')
            .remove(b'~');
        let enc = |s: &str| utf8_percent_encode(s, KEEP).to_string();
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        let mut q: Vec<(String, String)> = vec![("sslmode".into(), self.tls.mode.as_str().into())];
        let path = |p: &Option<PathBuf>| p.as_ref().map(|p| p.to_string_lossy().into_owned());
        if let Some(v) = path(&self.tls.ca_path) {
            q.push(("sslrootcert".into(), v));
        }
        if let Some(v) = path(&self.tls.client_cert) {
            q.push(("sslcert".into(), v));
        }
        if let Some(v) = path(&self.tls.client_key) {
            q.push(("sslkey".into(), v));
        }
        for (k, v) in &self.options {
            q.push((k.clone(), v.clone()));
        }
        let query: Vec<String> = q
            .iter()
            .map(|(k, v)| format!("{}={}", enc(k), enc(v)))
            .collect();
        format!(
            "postgresql://{}@{}:{}/{}?{}",
            enc(&self.user),
            host,
            self.port,
            enc(&self.database),
            query.join("&")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_crdb_cloud_style_url() {
        let (p, pw) = ConnectionProfile::from_url(
            "postgresql://alice:s%40cret@free-tier.gcp-us-central1.cockroachlabs.cloud:26257/defaultdb?sslmode=verify-full&sslrootcert=/path/ca.crt&options=--cluster%3Dmy-cluster-1234",
        )
        .unwrap();
        assert_eq!(p.user, "alice");
        assert_eq!(pw.as_deref(), Some("s@cret"));
        assert_eq!(p.host, "free-tier.gcp-us-central1.cockroachlabs.cloud");
        assert_eq!(p.port, 26257);
        assert_eq!(p.database, "defaultdb");
        assert_eq!(p.tls.mode, TlsMode::VerifyFull);
        assert_eq!(p.tls.ca_path, Some(PathBuf::from("/path/ca.crt")));
        // `options` passes through unchanged.
        assert_eq!(
            p.options.get("options").map(String::as_str),
            Some("--cluster=my-cluster-1234")
        );
        assert_eq!(p.expected_flavor, Some(ServerFlavor::Cockroach));
    }

    #[test]
    fn spec_example_url() {
        let (p, pw) = ConnectionProfile::from_url(
            "postgresql://user:pw@host:26257/db?sslmode=verify-full&sslrootcert=/path/ca.crt",
        )
        .unwrap();
        assert_eq!(
            (p.user.as_str(), pw.as_deref(), p.host.as_str(), p.port),
            ("user", Some("pw"), "host", 26257)
        );
        assert_eq!(p.database, "db");
        assert_eq!(p.tls.mode, TlsMode::VerifyFull);
    }

    #[test]
    fn defaults_and_postgres_scheme() {
        let (p, pw) = ConnectionProfile::from_url("postgres://me@localhost").unwrap();
        assert_eq!(
            (p.port, p.database.as_str(), p.tls.mode),
            (5432, "postgres", TlsMode::Prefer)
        );
        assert!(pw.is_none());
        assert_eq!(p.auth, AuthMethod::None);
    }

    #[test]
    fn rejects_bad_urls() {
        assert!(ConnectionProfile::from_url("mysql://x@y/z").is_err());
        assert!(ConnectionProfile::from_url("not a url").is_err());
        assert!(ConnectionProfile::from_url("postgres://x@y/z?sslmode=bogus").is_err());
    }

    #[test]
    fn a_password_in_the_query_string_is_a_password_not_an_option() {
        let (p, pw) = ConnectionProfile::from_url(
            "postgresql://u@h/db?password=Hunter2&sslpassword=KeyPass&passfile=/x&options=--cluster%3Dc",
        )
        .unwrap();
        assert_eq!(pw.as_deref(), Some("Hunter2"));
        assert_eq!(p.auth, AuthMethod::Password);
        let dump = format!("{p:?} {}", p.to_url());
        for secret in ["Hunter2", "KeyPass", "passfile"] {
            assert!(!dump.contains(secret), "{secret} leaked: {dump}");
        }
        assert_eq!(p.options.get("options").unwrap(), "--cluster=c");
        // The userinfo password wins over a query one.
        let (_, pw) = ConnectionProfile::from_url("postgresql://u:A@h/db?password=B").unwrap();
        assert_eq!(pw.as_deref(), Some("A"));
    }

    #[test]
    fn format_never_contains_password_and_round_trips() {
        let (p, _) = ConnectionProfile::from_url(
            "postgresql://al%20ice:pw@h:26257/my%2Fdb?sslmode=verify-ca&sslrootcert=/a%20b/ca.crt&options=--cluster%3Dx",
        )
        .unwrap();
        let url = p.to_url();
        assert!(!url.contains("pw@") && !url.contains(":pw"));
        let (q, pw) = ConnectionProfile::from_url(&url).unwrap();
        assert!(pw.is_none());
        assert_eq!(
            (q.user, q.host, q.port, q.database, q.tls, q.options),
            (p.user, p.host, p.port, p.database, p.tls, p.options)
        );
    }

    #[test]
    fn ipv6_host() {
        let (p, _) = ConnectionProfile::from_url("postgres://u@[::1]:5433/d").unwrap();
        assert_eq!((p.host.as_str(), p.port), ("::1", 5433));
        assert!(p.to_url().contains("[::1]:5433"));
    }

    #[test]
    fn validation() {
        let mut p = ConnectionProfile::new("x");
        assert!(p.validate().is_ok());
        p.name = " ".into();
        assert!(p.validate().is_err());
        p.name = "x".into();
        p.port = 0;
        assert!(p.validate().is_err());
        p.port = 5432;
        p.tls.mode = TlsMode::VerifyFull;
        p.tls.ca_path = Some("/definitely/not/here.crt".into());
        assert!(
            p.validate()
                .unwrap_err()
                .to_string()
                .contains("CA file not found")
        );
        p.tls.ca_path = None;
        p.tls.client_cert = Some("/x".into());
        assert!(p.validate().is_err());
    }
}
