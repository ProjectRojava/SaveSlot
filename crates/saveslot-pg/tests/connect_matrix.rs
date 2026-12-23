//! Phase 1 connect matrix: {PG, CRDB} x {no TLS, TLS verify-full, client cert}, flavor detection,
//! read-only enforcement and error classification. Skips when the databases are not configured.

mod common;

use std::time::{Duration, Instant};

use saveslot_core::{
    ConnectErrorKind, ConnectionProfile, CoreError, EngineKind, Secret, TlsMode, TlsState,
};
use saveslot_pg::{DriverRuntime, SessionHandle};

fn rt() -> DriverRuntime {
    DriverRuntime::with_defaults().unwrap()
}

fn connect_err(rt: &DriverRuntime, p: &ConnectionProfile, pw: Option<Secret>) -> ConnectErrorKind {
    match common::block_on(SessionHandle::connect(rt, p, pw)) {
        Err(CoreError::Connect { kind, details }) => {
            eprintln!("KIND {kind:?} :: {details}");
            kind
        }
        Err(other) => panic!("expected a classified connect error, got {other:?}"),
        Ok(_) => panic!("expected the connection to fail"),
    }
}

// ---- flavor detection ---------------------------------------------------------------------

#[test]
fn detects_postgres_flavor_and_version() {
    let Some(url) = common::pg_url() else { return };
    let rt = rt();
    let s = common::block_on(common::connect_url(&rt, &url)).unwrap();
    let i = s.info();
    assert_eq!(i.engine, EngineKind::Postgres);
    assert!(
        i.server_version.chars().next().unwrap().is_ascii_digit(),
        "{}",
        i.server_version
    );
    assert!(i.version_string.starts_with("PostgreSQL"));
    assert_eq!(
        (i.current_user.as_str(), i.current_database.as_str()),
        ("saveslot", "saveslot")
    );
    assert!(common::block_on(s.ping()).is_ok());
}

#[test]
fn detects_cockroach_flavor_and_version() {
    let Some(url) = common::crdb_url() else {
        return;
    };
    let rt = rt();
    let s = common::block_on(common::connect_url(&rt, &url)).unwrap();
    assert_eq!(s.info().engine, EngineKind::Cockroach);
    assert!(
        s.info().server_version.starts_with('v'),
        "{}",
        s.info().server_version
    );
    assert_eq!(s.info().tls, TlsState::Off);
}

// ---- TLS -----------------------------------------------------------------------------------

fn with_tls(url: &str, mode: TlsMode, ca: Option<&str>) -> (ConnectionProfile, Option<Secret>) {
    let dir = common::certs_dir().unwrap();
    let (mut p, pw) = common::profile(url);
    p.tls.mode = mode;
    p.tls.ca_path = ca.map(|f| dir.join(f));
    (p, pw)
}

#[test]
fn pg_verify_full_with_dev_ca() {
    let (Some(url), Some(_)) = (common::pg_tls_url(), common::certs_dir()) else {
        return;
    };
    let rt = rt();
    let (p, pw) = with_tls(&url, TlsMode::VerifyFull, Some("ca.crt"));
    let s = common::block_on(SessionHandle::connect(&rt, &p, pw)).unwrap();
    assert_eq!(s.info().tls, TlsState::Verified);
    let ssl = common::block_on(s.query(
        "select ssl from pg_stat_ssl where pid = pg_backend_pid()",
        1,
    ))
    .unwrap();
    assert_eq!(ssl.rows[0][0].as_str(), Some("t"));
}

#[test]
fn pg_wrong_ca_is_a_tls_verify_error() {
    let (Some(url), Some(_)) = (common::pg_tls_url(), common::certs_dir()) else {
        return;
    };
    let rt = rt();
    let (p, pw) = with_tls(&url, TlsMode::VerifyFull, Some("other-ca.crt"));
    assert!(matches!(
        connect_err(&rt, &p, pw),
        ConnectErrorKind::TlsVerify(_)
    ));
}

#[test]
fn pg_verify_full_without_ca_does_not_trust_the_dev_cert() {
    let (Some(url), Some(_)) = (common::pg_tls_url(), common::certs_dir()) else {
        return;
    };
    let rt = rt();
    let (p, pw) = with_tls(&url, TlsMode::VerifyFull, None);
    assert!(matches!(
        connect_err(&rt, &p, pw),
        ConnectErrorKind::TlsVerify(_)
    ));
}

#[test]
fn pg_require_encrypts_without_verifying_and_prefer_uses_tls_when_offered() {
    let (Some(url), Some(_)) = (common::pg_tls_url(), common::certs_dir()) else {
        return;
    };
    let rt = rt();
    for mode in [TlsMode::Require, TlsMode::Prefer] {
        let (p, pw) = with_tls(&url, mode, None);
        let s = common::block_on(SessionHandle::connect(&rt, &p, pw)).unwrap();
        assert_eq!(s.info().tls, TlsState::Unverified, "{mode:?}");
    }
}

#[test]
fn pg_prefer_falls_back_to_plain_when_server_has_no_tls() {
    let Some(url) = common::pg_url() else { return };
    let rt = rt();
    let (mut p, pw) = common::profile(&url);
    p.tls.mode = TlsMode::Prefer;
    let s = common::block_on(SessionHandle::connect(&rt, &p, pw)).unwrap();
    assert_eq!(s.info().tls, TlsState::Off);
    // ...but `require` against a non-TLS server must fail.
    p.tls.mode = TlsMode::Require;
    let (_, pw) = common::profile(&url);
    assert!(matches!(
        connect_err(&rt, &p, pw),
        ConnectErrorKind::TlsHandshake(_) | ConnectErrorKind::Other
    ));
}

#[test]
fn pg_verify_ca_skips_hostname_but_verify_full_does_not() {
    let (Some(url), Some(_)) = (common::pg_tls_url(), common::certs_dir()) else {
        return;
    };
    let rt = rt();
    // The IPv4-mapped address reaches the same container but is not in the certificate's SANs
    // (127.0.0.2 would do too, but only Linux answers on it).
    let other_name = "::ffff:127.0.0.1";
    let (mut p, pw) = with_tls(&url, TlsMode::VerifyCa, Some("ca.crt"));
    p.host = other_name.into();
    let s = common::block_on(SessionHandle::connect(&rt, &p, pw)).unwrap();
    assert_eq!(s.info().tls, TlsState::Verified);
    let (mut p, pw) = with_tls(&url, TlsMode::VerifyFull, Some("ca.crt"));
    p.host = other_name.into();
    assert!(matches!(
        connect_err(&rt, &p, pw),
        ConnectErrorKind::TlsVerify(_)
    ));
}

#[test]
fn crdb_secure_with_client_cert() {
    let (Some(url), Some(dir)) = (common::crdb_tls_url(), common::certs_dir()) else {
        return;
    };
    let rt = rt();
    let (mut p, pw) = with_tls(&url, TlsMode::VerifyFull, Some("ca.crt"));
    p.tls.client_cert = Some(dir.join("client.root.crt"));
    p.tls.client_key = Some(dir.join("client.root.key"));
    p.auth = saveslot_core::AuthMethod::Cert;
    let s = common::block_on(SessionHandle::connect(&rt, &p, pw)).unwrap();
    assert_eq!(s.info().engine, EngineKind::Cockroach);
    assert_eq!(s.info().tls, TlsState::Verified);
    assert_eq!(s.info().current_user, "root");
}

#[test]
fn crdb_secure_wrong_ca_is_a_tls_verify_error() {
    let (Some(url), Some(dir)) = (common::crdb_tls_url(), common::certs_dir()) else {
        return;
    };
    let rt = rt();
    let (mut p, pw) = with_tls(&url, TlsMode::VerifyFull, Some("other-ca.crt"));
    p.tls.client_cert = Some(dir.join("client.root.crt"));
    p.tls.client_key = Some(dir.join("client.root.key"));
    assert!(matches!(
        connect_err(&rt, &p, pw),
        ConnectErrorKind::TlsVerify(_)
    ));
}

#[test]
fn cancel_works_over_tls() {
    let (Some(url), Some(_)) = (common::pg_tls_url(), common::certs_dir()) else {
        return;
    };
    let rt = std::sync::Arc::new(rt());
    let (p, pw) = with_tls(&url, TlsMode::VerifyFull, Some("ca.crt"));
    let s = common::block_on(SessionHandle::connect(&rt, &p, pw)).unwrap();
    let s2 = s.clone();
    let q = std::thread::spawn(move || common::block_on(s2.query("select pg_sleep(30)", 1)));
    std::thread::sleep(Duration::from_millis(400));
    common::block_on(s.cancel(&rt)).unwrap();
    match q.join().unwrap() {
        Err(CoreError::Db(e)) => assert_eq!(e.sqlstate, "57014"),
        other => panic!("{other:?}"),
    }
}

// ---- error classification ----------------------------------------------------------------

#[test]
fn wrong_password_is_auth_failed() {
    let Some(url) = common::pg_url() else { return };
    let rt = rt();
    let (mut p, _) = common::profile(&url);
    p.tls.mode = TlsMode::Disable;
    assert_eq!(
        connect_err(&rt, &p, Some(Secret::new("definitely-wrong"))),
        ConnectErrorKind::AuthFailed
    );
}

#[test]
fn unknown_database_is_database_not_found_on_both() {
    let rt = rt();
    for url in [common::pg_url(), common::crdb_url()].into_iter().flatten() {
        let (mut p, pw) = common::profile(&url);
        p.database = "no_such_db_for_saveslot".into();
        assert_eq!(
            connect_err(&rt, &p, pw),
            ConnectErrorKind::DatabaseNotFound,
            "{url}"
        );
    }
}

#[test]
fn closed_port_is_refused() {
    let rt = rt();
    let mut p = ConnectionProfile::new("x");
    p.host = "127.0.0.1".into();
    p.port = 1;
    p.tls.mode = TlsMode::Disable;
    assert_eq!(connect_err(&rt, &p, None), ConnectErrorKind::Refused);
}

#[test]
fn unresolvable_host_is_dns() {
    let rt = rt();
    let mut p = ConnectionProfile::new("x");
    p.host = "no-such-host.invalid".into();
    p.tls.mode = TlsMode::Disable;
    assert_eq!(connect_err(&rt, &p, None), ConnectErrorKind::Dns);
}

#[test]
fn silent_server_times_out_and_dropping_the_future_aborts_the_connect() {
    let rt = rt();
    // Accepts TCP but never speaks the protocol.
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut p = ConnectionProfile::new("x");
    p.host = "127.0.0.1".into();
    p.port = l.local_addr().unwrap().port();
    p.connect_timeout = 1;
    p.tls.mode = TlsMode::Disable;
    let t = Instant::now();
    assert_eq!(connect_err(&rt, &p, None), ConnectErrorKind::Timeout);
    assert!(t.elapsed() < Duration::from_secs(4));

    // Dropping the future (what cancelling the GPUI task does) returns immediately.
    p.connect_timeout = 30;
    let t = Instant::now();
    {
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);
        let mut fut = std::pin::pin!(SessionHandle::connect(&rt, &p, None));
        let _ = fut.as_mut().poll(&mut cx);
    }
    assert!(t.elapsed() < Duration::from_secs(1));
    let _keep = l;
}

// ---- read-only enforcement, options -----------------------------------------------------

fn read_only_blocks_ddl(url: Option<String>) {
    let Some(url) = url else { return };
    let rt = rt();
    let (mut p, pw) = common::profile(&url);
    p.read_only = true;
    let s = common::block_on(SessionHandle::connect(&rt, &p, pw)).unwrap();
    assert!(s.info().read_only);
    match common::block_on(s.query("CREATE TABLE saveslot_ro_check ()", 1)) {
        Err(CoreError::Db(e)) => {
            assert_eq!(e.sqlstate, "25006", "{e:?}");
            assert!(
                e.message.to_lowercase().contains("read-only")
                    || e.message.to_lowercase().contains("read only")
            );
        }
        other => panic!("DDL must fail in read-only mode, got {other:?}"),
    }
    // Reads still work.
    assert!(common::block_on(s.query("select 1", 1)).is_ok());
}

#[test]
fn read_only_profile_blocks_writes_on_postgres() {
    read_only_blocks_ddl(common::pg_url());
}

#[test]
fn read_only_profile_blocks_writes_on_cockroach() {
    read_only_blocks_ddl(common::crdb_url());
}

#[test]
fn options_pass_through_unchanged() {
    let Some(url) = common::pg_url() else { return };
    let rt = rt();
    let (mut p, pw) = common::profile(&url);
    p.options
        .insert("options".into(), "-c statement_timeout=1234".into());
    let s = common::block_on(SessionHandle::connect(&rt, &p, pw)).unwrap();
    let r = common::block_on(s.query("show statement_timeout", 1)).unwrap();
    assert_eq!(r.rows[0][0].as_str(), Some("1234ms"));
}

#[test]
fn dropping_the_last_handle_closes_the_backend() {
    let Some(url) = common::pg_url() else { return };
    let rt = rt();
    let watcher = common::block_on(common::connect_url(&rt, &url)).unwrap();
    let s = common::block_on(common::connect_url(&rt, &url)).unwrap();
    let pid = common::block_on(s.query("select pg_backend_pid()", 1))
        .unwrap()
        .rows[0][0]
        .as_str()
        .unwrap()
        .to_owned();
    let alive = |w: &SessionHandle| {
        let sql = format!("select count(*) from pg_stat_activity where pid = {pid}");
        common::block_on(w.query(&sql, 1)).unwrap().rows[0][0]
            .as_str()
            .unwrap()
            == "1"
    };
    assert!(alive(&watcher));
    let clone = s.clone();
    drop(s);
    std::thread::sleep(Duration::from_millis(300));
    assert!(alive(&watcher), "a clone still holds the session open");
    drop(clone);
    let t = Instant::now();
    while alive(&watcher) {
        assert!(
            t.elapsed() < Duration::from_secs(3),
            "backend still alive after the last handle was dropped"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn per_request_timeout_is_available_and_leaves_the_session_usable() {
    let Some(url) = common::pg_url() else { return };
    let rt = std::sync::Arc::new(rt());
    let s = common::block_on(common::connect_url(&rt, &url)).unwrap();
    let r = common::block_on(s.query_timeout(
        "select pg_sleep(5)",
        1,
        Some(Duration::from_millis(300)),
    ));
    assert!(matches!(r, Err(CoreError::Timeout)), "{r:?}");
    common::block_on(s.cancel(&rt)).unwrap();
    // After the cancel the session answers again.
    let t = Instant::now();
    loop {
        match common::block_on(s.query("select 1", 1)) {
            Ok(rs) => {
                assert_eq!(rs.rows[0][0].as_str(), Some("1"));
                break;
            }
            Err(_) if t.elapsed() < Duration::from_secs(3) => {
                std::thread::sleep(Duration::from_millis(100))
            }
            Err(e) => panic!("{e:?}"),
        }
    }
}
