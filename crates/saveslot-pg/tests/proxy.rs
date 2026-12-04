//! Phase 9: connecting through SOCKS5 and HTTP CONNECT proxies, including TLS and cancel.

mod common;

use std::time::{Duration, Instant};

use saveslot_core::{ConnectErrorKind, ConnectionProfile, CoreError, Transport};
use saveslot_net::testing::{Behavior, TestProxy, http_connect_server, socks5_server};
use saveslot_pg::{DriverRuntime, SessionHandle};

fn servers() -> Vec<(&'static str, String)> {
    [("pg", common::pg_url()), ("crdb", common::crdb_url())]
        .into_iter()
        .filter_map(|(n, u)| u.map(|u| (n, u)))
        .collect()
}

fn via(p: &mut ConnectionProfile, socks: bool, proxy: &TestProxy, creds: Option<(&str, &str)>) {
    let (host, port, user) = (
        "127.0.0.1".to_owned(),
        proxy.port(),
        creds.map(|c| c.0.to_owned()),
    );
    p.transport = if socks {
        Transport::Socks5 { host, port, user }
    } else {
        Transport::HttpConnect { host, port, user }
    };
    if let Some((_, pw)) = creds {
        p.proxy_password = Some(saveslot_core::Secret::new(pw));
    }
}

fn connect(
    p: &ConnectionProfile,
    pw: Option<saveslot_core::Secret>,
) -> (DriverRuntime, Result<SessionHandle, CoreError>) {
    let rt = DriverRuntime::with_defaults().unwrap();
    let r = common::block_on(SessionHandle::connect(&rt, p, pw));
    (rt, r)
}

fn run_proxy_tests<F: Fn(&str, &str) -> (ConnectionProfile, Option<saveslot_core::Secret>)>(
    prep: F,
    urls: Vec<(&'static str, String)>,
) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    for (name, url) in urls {
        for socks in [true, false] {
            let kind = if socks { "socks5" } else { "http" };
            // Proxies must run on a tokio runtime that outlives the test body.
            let proxy = rt.block_on(async {
                if socks {
                    socks5_server(Some(("alice", "s3cret")), Behavior::Allow).await
                } else {
                    http_connect_server(Some(("alice", "s3cret")), Behavior::Allow).await
                }
            });
            let (mut p, pw) = prep(name, &url);
            via(&mut p, socks, &proxy, Some(("alice", "s3cret")));
            let (_rt, s) = connect(&p, pw.clone());
            let s = s.unwrap_or_else(|e| panic!("{name} via {kind}: {e}"));
            let rs = common::block_on(s.query("select 1::text", 1)).unwrap();
            assert_eq!(rs.rows[0][0].as_str(), Some("1"), "{name} via {kind}");
            assert_eq!(
                proxy.requested(),
                [format!("{}:{}", p.host, p.port)],
                "{name} via {kind}: the database host is named to the proxy"
            );

            // Cancel needs its own tunnel and must still work.
            let started = Instant::now();
            let sleeper = s.clone();
            let h = std::thread::spawn(move || {
                common::block_on(sleeper.query("select pg_sleep(30)", 1))
            });
            std::thread::sleep(Duration::from_millis(500));
            let rt2 = DriverRuntime::with_defaults().unwrap();
            common::block_on(s.cancel_until_idle(&rt2, Duration::from_secs(10))).unwrap();
            assert!(h.join().unwrap().is_err(), "{name} via {kind}: cancelled");
            assert!(
                started.elapsed() < Duration::from_secs(8),
                "{name} via {kind}: {:?}",
                started.elapsed()
            );
            assert!(
                proxy.requested().len() >= 2,
                "{name} via {kind}: the cancel went through the proxy too"
            );
            assert!(
                common::block_on(s.query("select 2::text", 1)).is_ok(),
                "usable after the cancel"
            );
        }
    }
}

#[test]
fn plain_connections_work_through_both_proxy_kinds_and_cancel_stays_in_the_tunnel() {
    run_proxy_tests(
        |_, url| {
            let (mut p, pw) = common::profile(url);
            p.tls.mode = saveslot_core::TlsMode::Disable;
            (p, pw)
        },
        servers(),
    );
}

#[test]
fn tls_runs_inside_the_tunnel() {
    // PostgreSQL with TLS only: the secure CockroachDB node wants a client certificate, which has
    // its own tests in connect_matrix.
    let urls: Vec<_> = common::pg_tls_url()
        .map(|u| ("pg-tls", u))
        .into_iter()
        .collect();
    run_proxy_tests(
        |_, url| {
            let (mut p, pw) = common::profile(url);
            // The dev certificates are for localhost; encrypt without verifying here, verification has its own tests.
            p.tls.mode = saveslot_core::TlsMode::Require;
            p.tls.ca_path = None;
            (p, pw)
        },
        urls,
    );
}

#[test]
fn proxy_failures_are_reported_as_proxy_problems() {
    let Some(url) = common::pg_url() else { return };
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (base, pw) = common::profile(&url);
    let kind_and_text = |r: Result<SessionHandle, CoreError>| match r {
        Err(CoreError::Connect { kind, details }) => (kind, details),
        other => panic!("expected a connect error, got {:?}", other.map(|_| ())),
    };

    // Wrong proxy password.
    let proxy = rt.block_on(socks5_server(Some(("alice", "s3cret")), Behavior::Allow));
    let mut p = base.clone();
    via(&mut p, true, &proxy, Some(("alice", "nope")));
    let (k, d) = kind_and_text(connect(&p, pw.clone()).1);
    assert_eq!(k, ConnectErrorKind::Proxy);
    assert!(d.contains("rejected the credentials"), "{d}");
    assert!(
        !d.contains("nope") && !d.contains("s3cret"),
        "no password in the message: {d}"
    );

    // The proxy refuses the target.
    let proxy = rt.block_on(http_connect_server(None, Behavior::Refuse));
    let mut p = base.clone();
    via(&mut p, false, &proxy, None);
    let (k, d) = kind_and_text(connect(&p, pw.clone()).1);
    assert_eq!(k, ConnectErrorKind::Proxy);
    assert!(d.contains("403"), "{d}");

    // No proxy there at all.
    let mut p = base.clone();
    p.transport = Transport::Socks5 {
        host: "127.0.0.1".into(),
        port: 1,
        user: None,
    };
    let (k, d) = kind_and_text(connect(&p, pw.clone()).1);
    assert_eq!(k, ConnectErrorKind::Proxy);
    assert!(d.contains("could not reach the proxy"), "{d}");

    // A silent proxy hits the connect timeout instead of hanging.
    let proxy = rt.block_on(socks5_server(None, Behavior::Silent));
    let mut p = base;
    p.connect_timeout = 1;
    via(&mut p, true, &proxy, None);
    let started = Instant::now();
    let (k, _) = kind_and_text(connect(&p, pw).1);
    assert!(
        matches!(k, ConnectErrorKind::Proxy | ConnectErrorKind::Timeout),
        "{k:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(5));
}
