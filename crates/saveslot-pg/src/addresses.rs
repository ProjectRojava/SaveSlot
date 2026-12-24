//! Connecting to a host name that resolves to several addresses (ADR-090).
//!
//! `tokio_postgres` tries every address too, but reports only the last error. `localhost` is
//! usually both 127.0.0.1 and ::1, so a wrong password on the first was reported as "connection
//! refused" by the second. Here an error from a server that answered is never replaced by one
//! from an address where nothing did.

use std::error::Error;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use saveslot_core::{ConnectionProfile, CoreError};
use tokio_postgres::tls::MakeTlsConnect;
use tokio_postgres::{Client, Config, Connection, Socket};

use crate::classify::connect_error;
use crate::session::CancelRoute;

/// Connect to the first address of the profile's host that accepts the session. `cfg` already names
/// the host (used to verify the certificate) and the port. Also returns how to cancel on that server.
pub(crate) async fn connect<T>(
    cfg: &Config,
    profile: &ConnectionProfile,
    tls: T,
) -> Result<(Client, Connection<Socket, T::Stream>, CancelRoute), CoreError>
where
    T: MakeTlsConnect<Socket> + Clone,
{
    let (host, port, timeout) = (&*profile.host, profile.port, profile.connect_timeout());
    // A path is a Unix socket directory: there is nothing to resolve.
    if host.starts_with('/') {
        let (client, conn) = cfg.connect(tls).await.map_err(|e| connect_error(&e))?;
        return Ok((client, conn, CancelRoute::SocketFile));
    }
    let started = Instant::now();
    let addrs: Vec<IpAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| connect_error(&e))?
        .map(|a| a.ip())
        .collect();
    let budget = timeout.saturating_sub(started.elapsed());
    match first_success(addrs, budget, |ip| {
        let (mut cfg, tls) = (cfg.clone(), tls.clone());
        cfg.hostaddr(ip);
        async move {
            cfg.connect(tls)
                .await
                .map(|(client, conn)| (client, conn, ip))
        }
    })
    .await
    {
        Ok((client, conn, ip)) => {
            let route = CancelRoute::Address(SocketAddr::new(ip, port), timeout);
            Ok((client, conn, route))
        }
        Err(Some(e)) => Err(connect_error(&e)),
        Err(None) => Err(connect_error(&io::Error::other(
            "the host name has no addresses",
        ))),
    }
}

/// Try `addrs` in order. On failure, returns the last error from a server that answered, else the
/// last error (`None` without addresses).
async fn first_success<T, E, F>(
    addrs: Vec<IpAddr>,
    budget: Duration,
    mut attempt: impl FnMut(IpAddr) -> F,
) -> Result<T, Option<E>>
where
    E: Error + 'static,
    F: Future<Output = Result<T, E>>,
{
    let started = Instant::now();
    let mut kept: Option<E> = None;
    for ip in addrs {
        let answered = kept.as_ref().is_some_and(server_answered);
        let result = if answered {
            // The caller's timeout would discard the error we hold, so an address that never
            // replies may only use part of the time that is left.
            let left = budget.saturating_sub(started.elapsed()) / 2;
            match tokio::time::timeout(left, attempt(ip)).await {
                Ok(r) => r,
                Err(_) => break,
            }
        } else {
            attempt(ip).await
        };
        match result {
            Ok(v) => return Ok(v),
            Err(e) if answered && !server_answered(&e) => {}
            Err(e) => kept = Some(e),
        }
    }
    Err(kept)
}

/// False when the error says that no connection to the address was made at all.
fn server_answered<E: Error + 'static>(err: &E) -> bool {
    let mut cur: Option<&(dyn Error + 'static)> = Some(err);
    while let Some(e) = cur {
        if let Some(io) = e.downcast_ref::<io::Error>() {
            return !matches!(
                io.kind(),
                io::ErrorKind::ConnectionRefused
                    | io::ErrorKind::TimedOut
                    | io::ErrorKind::HostUnreachable
                    | io::ErrorKind::NetworkUnreachable
                    | io::ErrorKind::AddrNotAvailable
            );
        }
        cur = e.source();
    }
    true
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, Ipv6Addr};

    use saveslot_core::ConnectErrorKind;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_postgres::NoTls;

    use super::*;

    const V4: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
    const V6: IpAddr = IpAddr::V6(Ipv6Addr::LOCALHOST);
    const BUDGET: Duration = Duration::from_secs(5);

    async fn error_kind(v4: io::ErrorKind, v6: io::ErrorKind) -> io::ErrorKind {
        first_success(vec![V4, V6], BUDGET, |ip| async move {
            Err::<(), _>(io::Error::from(if ip == V4 { v4 } else { v6 }))
        })
        .await
        .unwrap_err()
        .expect("two addresses were tried")
        .kind()
    }

    #[tokio::test]
    async fn an_answer_from_a_server_wins_whatever_the_address_order() {
        use io::ErrorKind::*;
        for silent in [
            ConnectionRefused,
            TimedOut,
            HostUnreachable,
            NetworkUnreachable,
            AddrNotAvailable,
        ] {
            assert_eq!(error_kind(InvalidData, silent).await, InvalidData);
            assert_eq!(error_kind(silent, InvalidData).await, InvalidData);
        }
        assert_eq!(
            error_kind(TimedOut, ConnectionRefused).await,
            ConnectionRefused
        );
    }

    #[tokio::test]
    async fn a_later_address_is_still_used_after_a_server_answered_with_an_error() {
        let got = first_success(vec![V4, V6], BUDGET, |ip| async move {
            if ip == V4 {
                Err(io::Error::from(io::ErrorKind::InvalidData))
            } else {
                Ok(ip)
            }
        })
        .await;
        assert_eq!(got.ok(), Some(V6));
    }

    #[tokio::test]
    async fn an_address_that_never_replies_does_not_outlast_the_budget_and_hide_the_answer() {
        let budget = Duration::from_millis(400);
        let run = first_success(vec![V4, V6], budget, |ip| async move {
            if ip == V6 {
                std::future::pending::<()>().await;
            }
            Err::<(), _>(io::Error::from(io::ErrorKind::InvalidData))
        });
        let err = tokio::time::timeout(budget, run)
            .await
            .expect("ends within the budget")
            .unwrap_err();
        assert_eq!(err.map(|e| e.kind()), Some(io::ErrorKind::InvalidData));
    }

    /// A server on 127.0.0.1 only that rejects every password, and nothing on ::1.
    #[tokio::test]
    async fn a_wrong_password_is_reported_when_another_address_refuses() {
        let listener = tokio::net::TcpListener::bind((V4, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let len = s.read_u32().await.unwrap() as usize;
            s.read_exact(&mut vec![0; len - 4]).await.unwrap();
            let body = b"SFATAL\0C28P01\0Mpassword authentication failed\0\0";
            s.write_u8(b'E').await.unwrap();
            s.write_u32(body.len() as u32 + 4).await.unwrap();
            s.write_all(body).await.unwrap();
        });
        let mut cfg = Config::new();
        cfg.host("localhost").port(port).user("u");
        let err = first_success(vec![V4, V6], BUDGET, |ip| {
            let mut cfg = cfg.clone();
            cfg.hostaddr(ip);
            async move { cfg.connect(NoTls).await.map(|_| ()) }
        })
        .await
        .unwrap_err()
        .expect("two addresses were tried");
        assert_eq!(
            crate::classify::classify(&err),
            ConnectErrorKind::AuthFailed
        );
        server.await.unwrap();
    }
}
