//! How a session reaches the server: TLS options, the refusal to send a password over a plain
//! link, proxy forwarding and local sockets. Nothing here talks SQL.

use std::time::Duration;

use mysql_async::{ClientIdentity, SslOpts};
use saveslot_core::{ConnectErrorKind, ConnectionProfile, TlsConfig, TlsMode, TlsState, Transport};
use tokio::io::AsyncReadExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

use crate::error::MySqlError;

/// What a profile's TLS setting means for the driver.
pub(crate) struct TlsPlan {
    /// `None` connects without TLS.
    pub(crate) ssl: Option<SslOpts>,
    /// `prefer`: when the server has no TLS, connect without it instead of failing.
    pub(crate) fallback_to_plain: bool,
    /// What a connection made with these options is worth, for the connection summary.
    pub(crate) state: TlsState,
}

pub(crate) fn tls_plan(tls: &TlsConfig, name: Option<&str>) -> Result<TlsPlan, MySqlError> {
    let (accept_invalid_chain, skip_name_check, fallback_to_plain, state) = match tls.mode {
        TlsMode::Disable => {
            return Ok(TlsPlan {
                ssl: None,
                fallback_to_plain: false,
                state: TlsState::Off,
            });
        }
        TlsMode::Prefer => (true, true, true, TlsState::Unverified),
        TlsMode::Require => (true, true, false, TlsState::Unverified),
        // mysql_async skips a name mismatch only when the TLS library's error text contains
        // `NotValidForName`, which current rustls no longer prints, so the chain cannot be
        // checked without the name. Checking both would be stricter than asked and checking
        // neither weaker; the mode is not offered until the driver is fixed.
        TlsMode::VerifyCa => {
            return Err(MySqlError::Unsupported(
                "verify-ca is not available for MySQL and MariaDB yet; use verify-full, which also checks the host name".into(),
            ));
        }
        TlsMode::VerifyFull => (false, false, false, TlsState::Verified),
    };
    let mut ssl = SslOpts::default()
        .with_danger_accept_invalid_certs(accept_invalid_chain)
        .with_danger_skip_domain_validation(skip_name_check)
        .with_danger_tls_hostname_override(name.map(str::to_owned));
    if let Some(ca) = &tls.ca_path {
        // An explicit CA is used exclusively, as for PostgreSQL.
        ssl = ssl
            .with_root_certs(vec![ca.clone().into()])
            .with_disable_built_in_roots(true);
    }
    if let (Some(cert), Some(key)) = (&tls.client_cert, &tls.client_key) {
        ssl = ssl.with_client_identity(Some(ClientIdentity::new(
            cert.clone().into(),
            key.clone().into(),
        )));
    }
    Ok(TlsPlan {
        ssl: Some(ssl),
        fallback_to_plain,
        state,
    })
}

/// `CLIENT_SECURE_CONNECTION` and `CLIENT_PLUGIN_AUTH` in the server's capability flags.
const CAP_SECURE_CONNECTION: u32 = 1 << 15;
const CAP_PLUGIN_AUTH: u32 = 1 << 19;

/// The authentication plugin the server names in its first packet (protocol 10), without
/// sending anything. `None` for a packet that is not a handshake or is cut short.
pub(crate) fn handshake_auth_plugin(payload: &[u8]) -> Option<String> {
    if *payload.first()? != 10 {
        return None;
    }
    let version_end = payload.get(1..)?.iter().position(|&b| b == 0)? + 1;
    // Connection id (4), first scramble part (8), filler (1).
    let mut at = version_end + 1 + 4 + 8 + 1;
    let word = |at: usize| -> Option<u32> {
        let b = payload.get(at..at + 2)?;
        Some(u32::from(u16::from_le_bytes([b[0], b[1]])))
    };
    let low = word(at)?;
    // Charset (1) and status (2) sit between the two halves of the flags.
    at += 2 + 3;
    let high = word(at)?;
    at += 2;
    let capabilities = low | (high << 16);
    let scramble_len = usize::from(*payload.get(at)?);
    // Length byte, then ten reserved bytes.
    at += 1 + 10;
    if capabilities & CAP_SECURE_CONNECTION != 0 {
        at += scramble_len.saturating_sub(8).max(13);
    }
    if capabilities & CAP_PLUGIN_AUTH == 0 {
        return None;
    }
    let rest = payload.get(at..)?;
    // Some servers leave the terminating zero off the name.
    let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
    let name = std::str::from_utf8(rest.get(..end)?).ok()?;
    (!name.is_empty()).then(|| name.to_owned())
}

/// What the user is told when the password would travel over an unencrypted link. Names the plugin
/// and the two ways out; never the password.
pub(crate) fn handshake_plugin_refusal(plugin: &str) -> String {
    format!(
        "The server checks passwords with {plugin}, and this connection is not encrypted. \
         The password would be sent encrypted with a key that the server sends over the same \
         unprotected link, which someone on the network could replace. Turn on TLS (prefer or \
         stronger), or allow the key exchange in the connection's settings."
    )
}

/// Whether to stop before sending a password: the server will ask for `caching_sha2_password`'s
/// full authentication, which on a link without TLS means an RSA exchange the user did not allow.
pub(crate) fn refuses_plain_password_exchange(
    plugin: Option<&str>,
    has_password: bool,
    allowed: bool,
) -> bool {
    has_password && !allowed && plugin == Some("caching_sha2_password")
}

/// Where a profile's sessions connect: over TCP (directly or through a proxy) or to a socket
/// file. Every connection attempt (the session, its cancel side connection, a handshake peek)
/// opens its own [`Endpoint`].
pub(crate) enum Route {
    Direct {
        host: String,
        port: u16,
    },
    /// A Unix socket file, or a Windows named pipe: local, so never encrypted and never proxied.
    Socket(String),
    Proxied {
        proxy: saveslot_net::ProxyConfig,
        host: String,
        port: u16,
        timeout: Duration,
    },
}

/// One way to reach the server for one connection, kept alive for as long as it is used.
pub(crate) struct Endpoint {
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) socket: Option<String>,
    /// Stops the local forwarder of a proxied route when the connection is dropped.
    _forwarder: Option<Forwarder>,
}

impl Route {
    pub(crate) fn of(profile: &ConnectionProfile) -> Result<Route, MySqlError> {
        let proxy = match &profile.transport {
            Transport::Direct => None,
            Transport::Socks5 { host, port, user } => {
                Some((saveslot_net::ProxyKind::Socks5, host, port, user))
            }
            Transport::HttpConnect { host, port, user } => {
                Some((saveslot_net::ProxyKind::HttpConnect, host, port, user))
            }
        };
        if saveslot_core::is_socket_path(&profile.host) {
            if proxy.is_some() {
                return Err(MySqlError::Connect {
                    kind: ConnectErrorKind::Other,
                    details: "a socket file is on this computer, so it cannot be reached through a proxy; choose direct".into(),
                });
            }
            return Ok(Route::Socket(profile.host.clone()));
        }
        Ok(match proxy {
            None => Route::Direct {
                host: profile.host.clone(),
                port: profile.port,
            },
            Some((kind, host, port, user)) => Route::Proxied {
                proxy: saveslot_net::ProxyConfig {
                    kind,
                    host: host.clone(),
                    port: *port,
                    user: user.clone(),
                    password: profile
                        .proxy_password
                        .as_ref()
                        .map(|s| s.expose().to_owned()),
                },
                host: profile.host.clone(),
                port: profile.port,
                timeout: profile.connect_timeout(),
            },
        })
    }

    /// The name the server's certificate must carry: the profile's own host, which a proxied
    /// connection no longer dials by name.
    pub(crate) fn certificate_name(&self) -> Option<&str> {
        match self {
            Route::Proxied { host, .. } => Some(host),
            _ => None,
        }
    }

    pub(crate) fn is_socket(&self) -> bool {
        matches!(self, Route::Socket(_))
    }

    pub(crate) async fn open(&self) -> Result<Endpoint, MySqlError> {
        match self {
            Route::Direct { host, port } => Ok(Endpoint {
                host: host.clone(),
                port: *port,
                socket: None,
                _forwarder: None,
            }),
            Route::Socket(path) => Ok(Endpoint {
                host: "localhost".into(),
                port: 0,
                socket: Some(path.clone()),
                _forwarder: None,
            }),
            Route::Proxied {
                proxy,
                host,
                port,
                timeout,
            } => {
                // The tunnel is made first, so a proxy that refuses is reported as the proxy's
                // doing and not as a driver that found its connection closed.
                let tunnel = saveslot_net::connect_via(proxy, host, *port, *timeout)
                    .await
                    .map_err(|e| MySqlError::Connect {
                        kind: ConnectErrorKind::Proxy,
                        details: e.to_string(),
                    })?;
                let (local_port, forwarder) = Forwarder::start(tunnel).await?;
                Ok(Endpoint {
                    host: "127.0.0.1".into(),
                    port: local_port,
                    socket: None,
                    _forwarder: Some(forwarder),
                })
            }
        }
    }
}

/// Hands one local connection to a tunnel the proxy already opened: the driver connects to
/// `127.0.0.1` and the bytes go through the proxy. It takes exactly one connection and then
/// stops listening.
struct Forwarder(JoinHandle<()>);

impl Forwarder {
    async fn start(tunnel: TcpStream) -> Result<(u16, Forwarder), MySqlError> {
        let local_error = |e: std::io::Error| MySqlError::Connect {
            kind: ConnectErrorKind::Other,
            details: format!("could not open a local port for the proxy tunnel: {e}"),
        };
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(local_error)?;
        let port = listener.local_addr().map_err(local_error)?.port();
        let task = tokio::spawn(async move {
            if let Ok((mut inbound, _)) = listener.accept().await {
                let mut tunnel = tunnel;
                let _ = tokio::io::copy_bidirectional(&mut inbound, &mut tunnel).await;
            }
        });
        Ok((port, Forwarder(task)))
    }
}

impl Drop for Forwarder {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The plugin the server will start authenticating with, read from its greeting. Nothing is
/// sent: the server speaks first, and the connection is closed again. `None` when the greeting
/// cannot be read; the real connect then fails with its own error.
pub(crate) async fn peek_auth_plugin(endpoint: &Endpoint, limit: Duration) -> Option<String> {
    let read = async {
        let mut stream = TcpStream::connect((endpoint.host.as_str(), endpoint.port))
            .await
            .ok()?;
        let mut header = [0u8; 4];
        stream.read_exact(&mut header).await.ok()?;
        let len =
            usize::from(header[0]) | usize::from(header[1]) << 8 | usize::from(header[2]) << 16;
        // A greeting is a few dozen bytes; anything large is not one.
        if len == 0 || len > 4096 {
            return None;
        }
        let mut payload = vec![0u8; len];
        stream.read_exact(&mut payload).await.ok()?;
        handshake_auth_plugin(&payload)
    };
    tokio::time::timeout(limit, read).await.ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn cfg(mode: TlsMode) -> TlsConfig {
        TlsConfig {
            mode,
            ..TlsConfig::default()
        }
    }

    fn plan(tls: &TlsConfig, name: Option<&str>) -> TlsPlan {
        tls_plan(tls, name).expect("a plan for a supported mode")
    }

    #[test]
    fn disable_asks_for_no_tls() {
        let plan = plan(&cfg(TlsMode::Disable), None);
        assert!(plan.ssl.is_none());
        assert_eq!(plan.state, TlsState::Off);
    }

    #[test]
    fn prefer_encrypts_without_verifying_and_may_fall_back() {
        let plan = plan(&cfg(TlsMode::Prefer), None);
        let ssl = plan.ssl.expect("prefer tries TLS first");
        assert!(ssl.accept_invalid_certs() && ssl.skip_domain_validation());
        assert!(plan.fallback_to_plain);
        assert_eq!(plan.state, TlsState::Unverified);
    }

    #[test]
    fn require_encrypts_without_verifying_and_never_falls_back() {
        let plan = plan(&cfg(TlsMode::Require), None);
        let ssl = plan.ssl.expect("require uses TLS");
        assert!(ssl.accept_invalid_certs() && ssl.skip_domain_validation());
        assert!(!plan.fallback_to_plain);
        assert_eq!(plan.state, TlsState::Unverified);
    }

    #[test]
    fn verify_ca_is_refused_because_the_driver_cannot_check_the_chain_alone() {
        // mysql_async skips a name mismatch only when the TLS library's error text contains
        // `NotValidForName`, which current rustls no longer prints. Checking the name as well
        // would be stricter than asked, and checking nothing weaker, so the mode is not offered.
        let Err(e) = tls_plan(&cfg(TlsMode::VerifyCa), None) else {
            panic!("verify-ca must be refused")
        };
        assert!(matches!(e, MySqlError::Unsupported(m) if m.contains("verify-full")));
    }

    #[test]
    fn verify_full_checks_the_chain_and_the_name() {
        let plan = plan(&cfg(TlsMode::VerifyFull), None);
        let ssl = plan.ssl.expect("verify-full uses TLS");
        assert!(!ssl.accept_invalid_certs() && !ssl.skip_domain_validation());
        assert_eq!(plan.state, TlsState::Verified);
    }

    #[test]
    fn an_explicit_ca_is_the_only_trust_root() {
        let mut tls = cfg(TlsMode::VerifyFull);
        tls.ca_path = Some(PathBuf::from("/certs/ca.crt"));
        let ssl = plan(&tls, None).ssl.expect("TLS");
        assert_eq!(ssl.root_certs().len(), 1);
        assert!(ssl.disable_built_in_roots());
        let plain = plan(&cfg(TlsMode::VerifyFull), None).ssl.expect("TLS");
        assert!(plain.root_certs().is_empty() && !plain.disable_built_in_roots());
    }

    #[test]
    fn a_client_certificate_needs_both_files() {
        let mut tls = cfg(TlsMode::VerifyFull);
        tls.client_cert = Some(PathBuf::from("/certs/client.crt"));
        assert!(
            plan(&tls, None)
                .ssl
                .expect("TLS")
                .client_identity()
                .is_none()
        );
        tls.client_key = Some(PathBuf::from("/certs/client.key"));
        assert!(
            plan(&tls, None)
                .ssl
                .expect("TLS")
                .client_identity()
                .is_some()
        );
    }

    #[test]
    fn the_certificate_is_checked_against_the_profiles_host_not_the_tunnel() {
        let ssl = plan(&cfg(TlsMode::VerifyFull), Some("db.example.com"))
            .ssl
            .expect("TLS");
        assert_eq!(ssl.tls_hostname_override(), Some("db.example.com"));
        let direct = plan(&cfg(TlsMode::VerifyFull), None).ssl.expect("TLS");
        assert_eq!(direct.tls_hostname_override(), None);
    }

    /// A protocol-10 handshake the way MySQL 8 and MariaDB send it.
    fn handshake(version: &str, plugin: Option<&str>) -> Vec<u8> {
        let mut p = vec![10];
        p.extend_from_slice(version.as_bytes());
        p.push(0);
        p.extend_from_slice(&[7, 0, 0, 0]); // connection id
        p.extend_from_slice(&[1; 8]); // scramble, part 1
        p.push(0);
        // PROTOCOL_41 | SECURE_CONNECTION low bits, PLUGIN_AUTH high bit
        p.extend_from_slice(&[0x00, 0xff]);
        p.push(255); // charset
        p.extend_from_slice(&[2, 0]); // status
        p.extend_from_slice(&[0xff, 0xdf]); // capability upper half, PLUGIN_AUTH set
        p.push(21); // length of the scramble
        p.extend_from_slice(&[0; 10]);
        p.extend_from_slice(&[2; 13]); // scramble, part 2
        if let Some(name) = plugin {
            p.extend_from_slice(name.as_bytes());
            p.push(0);
        }
        p
    }

    #[test]
    fn the_handshake_names_its_default_plugin() {
        let p = handshake("8.4.3", Some("caching_sha2_password"));
        assert_eq!(
            handshake_auth_plugin(&p).as_deref(),
            Some("caching_sha2_password")
        );
        let m = handshake("5.5.5-11.8.2-MariaDB", Some("mysql_native_password"));
        assert_eq!(
            handshake_auth_plugin(&m).as_deref(),
            Some("mysql_native_password")
        );
    }

    #[test]
    fn a_packet_that_is_not_a_handshake_names_no_plugin() {
        assert_eq!(handshake_auth_plugin(&[]), None);
        // An error packet (0xff) such as "too many connections".
        assert_eq!(handshake_auth_plugin(&[0xff, 0x10, 0x04, b'x']), None);
        assert_eq!(handshake_auth_plugin(&handshake("8.4.3", None)), None);
    }

    #[test]
    fn a_truncated_handshake_never_panics_or_invents_a_name() {
        let name = "caching_sha2_password";
        let full = handshake("8.4.3", Some(name));
        for cut in 0..full.len() {
            // A cut inside the name cannot be told from a server that leaves off the final zero
            // byte, so a prefix of the real name is the most it may report.
            if let Some(got) = handshake_auth_plugin(&full[..cut]) {
                assert!(name.starts_with(&got), "cut at {cut} gave {got:?}");
            }
        }
    }

    #[test]
    fn only_a_password_for_caching_sha2_needs_the_users_say_so() {
        let sha2 = Some("caching_sha2_password");
        assert!(refuses_plain_password_exchange(sha2, true, false));
        assert!(!refuses_plain_password_exchange(sha2, true, true));
        assert!(!refuses_plain_password_exchange(sha2, false, false));
        assert!(!refuses_plain_password_exchange(
            Some("mysql_native_password"),
            true,
            false
        ));
        assert!(!refuses_plain_password_exchange(None, true, false));
    }
}
