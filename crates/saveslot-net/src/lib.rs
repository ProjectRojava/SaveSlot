//! Proxy transports for database connections: SOCKS5 (RFC 1928, with RFC 1929 user/password) and
//! HTTP `CONNECT`. Each function dials the proxy, asks it to open a tunnel to the database host
//! and hands back the connected stream, ready for the PostgreSQL protocol (and TLS) to run over it.
//!
//! The target host name is sent to the proxy as a name, not resolved locally, so a proxy that is the
//! only thing with access to internal DNS works. Nothing here logs credentials or tunnelled bytes.

mod http;
mod socks5;
#[cfg(feature = "testing")]
pub mod testing;

use std::time::Duration;

use tokio::net::TcpStream;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyKind {
    Socks5,
    HttpConnect,
}

#[derive(Clone)]
pub struct ProxyConfig {
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    /// User name for proxy authentication (SOCKS5 user/password, HTTP `Proxy-Authorization: Basic`).
    pub user: Option<String>,
    pub password: Option<String>,
}

// The password must never show up in logs or panics.
impl std::fmt::Debug for ProxyConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProxyConfig")
            .field("kind", &self.kind)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("password", &self.password.as_ref().map(|_| "<hidden>"))
            .finish()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum NetError {
    #[error("could not reach the proxy {proxy}: {source}")]
    ProxyUnreachable {
        proxy: String,
        #[source]
        source: std::io::Error,
    },
    #[error("the proxy asked for authentication and rejected the credentials")]
    ProxyAuthFailed,
    #[error("the proxy refused the connection: {0}")]
    ProxyRefused(String),
    #[error("the proxy did not behave like a {kind}: {detail}")]
    Protocol { kind: &'static str, detail: String },
    #[error("the proxy did not answer within {0} s")]
    Timeout(u64),
}

/// Open a tunnel to `target_host:target_port` through `proxy`. The whole handshake is bounded by `timeout`.
pub async fn connect_via(
    proxy: &ProxyConfig,
    target_host: &str,
    target_port: u16,
    timeout: Duration,
) -> Result<TcpStream, NetError> {
    let run = async {
        let mut stream = TcpStream::connect((proxy.host.as_str(), proxy.port))
            .await
            .map_err(|source| NetError::ProxyUnreachable {
                proxy: format!("{}:{}", proxy.host, proxy.port),
                source,
            })?;
        let _ = stream.set_nodelay(true);
        match proxy.kind {
            ProxyKind::Socks5 => {
                socks5::handshake(&mut stream, proxy, target_host, target_port).await?
            }
            ProxyKind::HttpConnect => {
                http::handshake(&mut stream, proxy, target_host, target_port).await?
            }
        }
        Ok(stream)
    };
    tokio::time::timeout(timeout, run)
        .await
        .map_err(|_| NetError::Timeout(timeout.as_secs()))?
}

pub(crate) fn io_err(kind: &'static str, e: std::io::Error) -> NetError {
    NetError::Protocol {
        kind,
        detail: if e.kind() == std::io::ErrorKind::UnexpectedEof {
            "the connection closed during the handshake".into()
        } else {
            e.to_string()
        },
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::testing::*;
    use super::*;

    const T: Duration = Duration::from_secs(5);

    /// An echo server standing in for the database.
    async fn echo() -> (u16, tokio::task::JoinHandle<()>) {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let h = tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = l.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    while let Ok(n) = s.read(&mut buf).await {
                        if n == 0 || s.write_all(&buf[..n]).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });
        (port, h)
    }

    fn cfg(kind: ProxyKind, p: &TestProxy, auth: Option<(&str, &str)>) -> ProxyConfig {
        ProxyConfig {
            kind,
            host: "127.0.0.1".into(),
            port: p.port(),
            user: auth.map(|a| a.0.to_owned()),
            password: auth.map(|a| a.1.to_owned()),
        }
    }

    async fn round_trip(mut s: TcpStream) {
        s.write_all(b"ping through the tunnel").await.unwrap();
        let mut buf = [0u8; 23];
        s.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"ping through the tunnel");
    }

    #[tokio::test]
    async fn both_proxy_kinds_carry_bytes_and_send_the_name_not_an_address() {
        let (port, _echo) = echo().await;
        for (kind, srv) in [
            (
                ProxyKind::Socks5,
                socks5_server(None, Behavior::Allow).await,
            ),
            (
                ProxyKind::HttpConnect,
                http_connect_server(None, Behavior::Allow).await,
            ),
        ] {
            let s = connect_via(&cfg(kind, &srv, None), "localhost", port, T)
                .await
                .unwrap();
            round_trip(s).await;
            assert_eq!(
                srv.requested(),
                [format!("localhost:{port}")],
                "{kind:?}: the proxy resolves the name"
            );
            // A literal address is sent as an address.
            let s = connect_via(&cfg(kind, &srv, None), "127.0.0.1", port, T)
                .await
                .unwrap();
            round_trip(s).await;
            assert_eq!(srv.requested()[1], format!("127.0.0.1:{port}"));
        }
    }

    #[tokio::test]
    async fn ipv6_targets_work_through_both() {
        let l = TcpListener::bind("[::1]:0").await;
        let Ok(l) = l else { return }; // no IPv6 on this machine
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                s.write_all(b"v6").await.unwrap();
                let _ = s.shutdown().await;
            }
        });
        for kind in [ProxyKind::Socks5, ProxyKind::HttpConnect] {
            let srv = match kind {
                ProxyKind::Socks5 => socks5_server(None, Behavior::Allow).await,
                ProxyKind::HttpConnect => http_connect_server(None, Behavior::Allow).await,
            };
            let mut s = connect_via(&cfg(kind, &srv, None), "::1", port, T)
                .await
                .unwrap();
            let mut buf = [0u8; 2];
            s.read_exact(&mut buf).await.unwrap();
            assert_eq!(&buf, b"v6", "{kind:?}");
        }
    }

    #[tokio::test]
    async fn credentials_are_checked() {
        let (port, _echo) = echo().await;
        let socks = socks5_server(Some(("alice", "s3cret")), Behavior::Allow).await;
        let http = http_connect_server(Some(("alice", "s3cret")), Behavior::Allow).await;
        for (kind, srv) in [(ProxyKind::Socks5, &socks), (ProxyKind::HttpConnect, &http)] {
            let ok = connect_via(
                &cfg(kind, srv, Some(("alice", "s3cret"))),
                "localhost",
                port,
                T,
            )
            .await
            .unwrap();
            round_trip(ok).await;
            for bad in [Some(("alice", "wrong")), Some(("mallory", "s3cret")), None] {
                let e = connect_via(&cfg(kind, srv, bad), "localhost", port, T)
                    .await
                    .unwrap_err();
                assert!(
                    matches!(e, NetError::ProxyAuthFailed | NetError::ProxyRefused(_)),
                    "{kind:?} {bad:?}: {e}"
                );
            }
        }
    }

    #[tokio::test]
    async fn a_refusing_proxy_says_why() {
        let socks = socks5_server(None, Behavior::Refuse).await;
        let e = connect_via(&cfg(ProxyKind::Socks5, &socks, None), "db", 5432, T)
            .await
            .unwrap_err();
        assert!(
            matches!(&e, NetError::ProxyRefused(m) if m.contains("not allowed")),
            "{e}"
        );
        let http = http_connect_server(None, Behavior::Refuse).await;
        let e = connect_via(&cfg(ProxyKind::HttpConnect, &http, None), "db", 5432, T)
            .await
            .unwrap_err();
        assert!(
            matches!(&e, NetError::ProxyRefused(m) if m.contains("403")),
            "{e}"
        );
    }

    #[tokio::test]
    async fn an_unreachable_target_is_the_proxys_error() {
        let socks = socks5_server(None, Behavior::Allow).await;
        // Nothing listens on port 9 here.
        let e = connect_via(&cfg(ProxyKind::Socks5, &socks, None), "127.0.0.1", 9, T)
            .await
            .unwrap_err();
        assert!(
            matches!(&e, NetError::ProxyRefused(m) if m.contains("refused")),
            "{e}"
        );
        let http = http_connect_server(None, Behavior::Allow).await;
        let e = connect_via(&cfg(ProxyKind::HttpConnect, &http, None), "127.0.0.1", 9, T)
            .await
            .unwrap_err();
        assert!(
            matches!(&e, NetError::ProxyRefused(m) if m.contains("502")),
            "{e}"
        );
    }

    #[tokio::test]
    async fn a_silent_proxy_times_out_and_a_missing_one_is_unreachable() {
        let silent = socks5_server(None, Behavior::Silent).await;
        let started = std::time::Instant::now();
        let e = connect_via(
            &cfg(ProxyKind::Socks5, &silent, None),
            "db",
            5432,
            Duration::from_millis(300),
        )
        .await
        .unwrap_err();
        assert!(matches!(e, NetError::Timeout(_)), "{e}");
        assert!(started.elapsed() < Duration::from_secs(3));
        let mut gone = cfg(ProxyKind::Socks5, &silent, None);
        gone.port = 1;
        let e = connect_via(&gone, "db", 5432, T).await.unwrap_err();
        assert!(matches!(e, NetError::ProxyUnreachable { .. }), "{e}");
    }

    #[tokio::test]
    async fn something_that_is_not_a_proxy_is_reported_as_such() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = l.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let _ = s.write_all(b"SSH-2.0-OpenSSH\r\n\r\n").await;
                    tokio::time::sleep(Duration::from_millis(200)).await;
                });
            }
        });
        for kind in [ProxyKind::Socks5, ProxyKind::HttpConnect] {
            let c = ProxyConfig {
                kind,
                host: "127.0.0.1".into(),
                port,
                user: None,
                password: None,
            };
            let e = connect_via(&c, "db", 5432, T).await.unwrap_err();
            assert!(matches!(e, NetError::Protocol { .. }), "{kind:?}: {e}");
        }
    }

    #[test]
    fn the_password_is_hidden_in_debug_output() {
        let c = ProxyConfig {
            kind: ProxyKind::Socks5,
            host: "h".into(),
            port: 1,
            user: Some("u".into()),
            password: Some("TopSecret".into()),
        };
        assert!(!format!("{c:?}").contains("TopSecret"));
    }
}
