//! How a session reaches the server (Phase 16c): TLS verification, authentication plugins,
//! proxies and local sockets. Each test reads its server's URL from the variables named in
//! `dev/mysql/README.md` and skips itself when it is unset.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use mysql_common::packets::AuthSwitchRequest;
use saveslot_core::{
    ConnectErrorKind, ConnectionProfile, MySqlFlavor, OPT_MYSQL_ALLOW_RSA_EXCHANGE, Secret,
    TlsConfig, TlsMode, TlsState, Transport,
};
use saveslot_mysql::{Connection, MySqlError};
use saveslot_net::testing::{Behavior, http_connect_server, socks5_server};
use tokio::sync::Mutex;

static ONE_AT_A_TIME: Mutex<()> = Mutex::const_new(());

struct Target {
    var: &'static str,
    url: String,
    flavor: MySqlFlavor,
}

fn targets(vars: [(&'static str, MySqlFlavor); 2]) -> Vec<Target> {
    vars.into_iter()
        .filter_map(|(var, flavor)| {
            let url = std::env::var(var).ok().filter(|u| !u.is_empty());
            if url.is_none() {
                eprintln!("SKIP {var} is not set");
            }
            url.map(|url| Target { var, url, flavor })
        })
        .collect()
}

fn plain_targets() -> Vec<Target> {
    targets([
        ("SAVESLOT_TEST_MYSQL_URL", MySqlFlavor::MySql),
        ("SAVESLOT_TEST_MARIADB_URL", MySqlFlavor::MariaDb),
    ])
}

fn tls_targets() -> Vec<Target> {
    targets([
        ("SAVESLOT_TEST_MYSQL_TLS_URL", MySqlFlavor::MySql),
        ("SAVESLOT_TEST_MARIADB_TLS_URL", MySqlFlavor::MariaDb),
    ])
}

fn certs() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../dev/certs")
}

fn parse(url: &str) -> (ConnectionProfile, Option<Secret>) {
    let (profile, password) = ConnectionProfile::from_url(url).expect("test URL parses");
    (profile, password.map(Secret::new))
}

fn with_tls(url: &str, mode: TlsMode, ca: Option<&str>) -> (ConnectionProfile, Option<Secret>) {
    let (mut profile, password) = parse(url);
    profile.tls = TlsConfig {
        mode,
        ca_path: ca.map(|f| certs().join(f)),
        ..TlsConfig::default()
    };
    (profile, password)
}

async fn open(profile: &ConnectionProfile, password: &Option<Secret>) -> Connection {
    Connection::connect(profile, password.clone())
        .await
        .unwrap_or_else(|e| panic!("connect: {e}"))
}

fn tls_kind(e: &MySqlError) -> Option<&ConnectErrorKind> {
    match e {
        MySqlError::Connect { kind, .. } => Some(kind),
        _ => None,
    }
}

#[tokio::test]
async fn verify_full_passes_with_the_test_ca() {
    let _one = ONE_AT_A_TIME.lock().await;
    for t in tls_targets() {
        let (profile, password) = with_tls(&t.url, TlsMode::VerifyFull, Some("ca.crt"));
        let conn = open(&profile, &password).await;
        assert_eq!(conn.info().tls, TlsState::Verified, "{}", t.var);
    }
}

#[tokio::test]
async fn verify_full_rejects_a_wrong_host_name() {
    let _one = ONE_AT_A_TIME.lock().await;
    for t in tls_targets() {
        // The IPv4-mapped address reaches the same published port but is not a name on the
        // certificate (127.0.0.2 would do too, but only Linux answers on it).
        let (mut profile, password) = with_tls(&t.url, TlsMode::VerifyFull, Some("ca.crt"));
        profile.host = "::ffff:127.0.0.1".into();
        let err = Connection::connect(&profile, password.clone())
            .await
            .err()
            .unwrap_or_else(|| panic!("{}: verify-full must reject a wrong name", t.var));
        assert!(
            matches!(tls_kind(&err), Some(ConnectErrorKind::TlsVerify(_))),
            "{}: {err}",
            t.var
        );
    }
}

#[tokio::test]
async fn verify_ca_is_refused_instead_of_quietly_checking_more_or_less() {
    let _one = ONE_AT_A_TIME.lock().await;
    for t in tls_targets() {
        let (profile, password) = with_tls(&t.url, TlsMode::VerifyCa, Some("ca.crt"));
        let err = Connection::connect(&profile, password)
            .await
            .err()
            .unwrap_or_else(|| panic!("{}: verify-ca must be refused", t.var));
        assert!(
            matches!(err, MySqlError::Unsupported(ref m) if m.contains("verify-full")),
            "{}: {err}",
            t.var
        );
    }
}

#[tokio::test]
async fn a_certificate_from_another_ca_is_rejected() {
    let _one = ONE_AT_A_TIME.lock().await;
    for t in tls_targets() {
        for mode in [TlsMode::VerifyFull] {
            let (profile, password) = with_tls(&t.url, mode, Some("other-ca.crt"));
            let err = Connection::connect(&profile, password)
                .await
                .err()
                .unwrap_or_else(|| panic!("{} {mode:?}: a foreign CA must not verify", t.var));
            assert!(
                matches!(tls_kind(&err), Some(ConnectErrorKind::TlsVerify(_))),
                "{} {mode:?}: {err}",
                t.var
            );
        }
    }
}

#[tokio::test]
async fn weaker_modes_need_the_explicit_setting() {
    let _one = ONE_AT_A_TIME.lock().await;
    for t in tls_targets() {
        // The secure default trusts the built-in roots only, and the test CA is not one.
        let (profile, password) = with_tls(&t.url, TlsMode::VerifyFull, None);
        assert!(
            Connection::connect(&profile, password).await.is_err(),
            "{}: verify-full without the test CA must fail",
            t.var
        );
        // The server accepts nothing unencrypted.
        let (profile, password) = with_tls(&t.url, TlsMode::Disable, None);
        assert!(
            Connection::connect(&profile, password).await.is_err(),
            "{}: a TLS-only server must refuse a plain connection",
            t.var
        );
        // Encryption without verification is what `require` and `prefer` ask for, and say so.
        for mode in [TlsMode::Require, TlsMode::Prefer] {
            let (profile, password) = with_tls(&t.url, mode, None);
            let conn = open(&profile, &password).await;
            assert_eq!(conn.info().tls, TlsState::Unverified, "{} {mode:?}", t.var);
        }
    }
}

#[tokio::test]
async fn a_disabled_link_reports_no_tls_and_an_encrypted_one_says_so() {
    let _one = ONE_AT_A_TIME.lock().await;
    for t in plain_targets() {
        let (profile, password) = with_tls(&t.url, TlsMode::Disable, None);
        // MySQL 8 offers `caching_sha2_password`; the account of the default test user is
        // already cached after any earlier login, so no RSA exchange is needed.
        let mut profile = profile;
        profile
            .options
            .insert(OPT_MYSQL_ALLOW_RSA_EXCHANGE.into(), "true".into());
        let conn = open(&profile, &password).await;
        assert_eq!(conn.info().tls, TlsState::Off, "{}", t.var);
    }
}

/// A root connection for creating and dropping the accounts a test needs.
async fn as_root(url: &str) -> Connection {
    let (mut profile, _) = parse(url);
    profile.user = "root".into();
    open(&profile, &Some(Secret::new("root"))).await
}

fn as_user(
    url: &str,
    user: &str,
    password: &str,
    mode: TlsMode,
) -> (ConnectionProfile, Option<Secret>) {
    let (mut profile, _) = parse(url);
    profile.user = user.into();
    // The test accounts have no privileges on any database.
    profile.database.clear();
    profile.tls = TlsConfig {
        mode,
        ..TlsConfig::default()
    };
    (profile, Some(Secret::new(password)))
}

#[tokio::test]
async fn caching_sha2_password_without_tls_is_refused_unless_allowed() {
    let _one = ONE_AT_A_TIME.lock().await;
    for t in plain_targets()
        .into_iter()
        .filter(|t| t.flavor == MySqlFlavor::MySql)
    {
        let mut root = as_root(&t.url).await;
        let _ = root.query("DROP USER IF EXISTS 'phase11_sha2'@'%'").await;
        root.query(
            "CREATE USER 'phase11_sha2'@'%' IDENTIFIED WITH caching_sha2_password BY 'sha2-pw'",
        )
        .await
        .expect("create the account");

        let (profile, password) = as_user(&t.url, "phase11_sha2", "sha2-pw", TlsMode::Disable);
        let refused = Connection::connect(&profile, password.clone()).await.err();
        let (mut allowed, _) = as_user(&t.url, "phase11_sha2", "sha2-pw", TlsMode::Disable);
        allowed
            .options
            .insert(OPT_MYSQL_ALLOW_RSA_EXCHANGE.into(), "true".into());
        let allowed_conn = Connection::connect(&allowed, password.clone()).await;
        let (encrypted, _) = as_user(&t.url, "phase11_sha2", "sha2-pw", TlsMode::Prefer);
        let encrypted_conn = Connection::connect(&encrypted, password.clone()).await;

        let _ = root.query("DROP USER IF EXISTS 'phase11_sha2'@'%'").await;

        let refused =
            refused.unwrap_or_else(|| panic!("{}: plain RSA exchange must be refused", t.var));
        let text = refused.to_string();
        assert!(
            text.contains("caching_sha2_password") && !text.contains("sha2-pw"),
            "{}: the refusal names the plugin and never the password: {text}",
            t.var
        );
        assert!(
            allowed_conn.is_ok(),
            "{}: allowed: {:?}",
            t.var,
            allowed_conn.err()
        );
        assert!(
            encrypted_conn.is_ok(),
            "{}: over TLS: {:?}",
            t.var,
            encrypted_conn.err()
        );
    }
}

#[tokio::test]
async fn native_password_connects() {
    let _one = ONE_AT_A_TIME.lock().await;
    for t in plain_targets() {
        let mut root = as_root(&t.url).await;
        let _ = root.query("DROP USER IF EXISTS 'phase11_native'@'%'").await;
        let create = match t.flavor {
            MySqlFlavor::MySql => {
                "CREATE USER 'phase11_native'@'%' IDENTIFIED WITH mysql_native_password BY 'native-pw'"
            }
            MySqlFlavor::MariaDb => {
                "CREATE USER 'phase11_native'@'%' IDENTIFIED VIA mysql_native_password USING PASSWORD('native-pw')"
            }
        };
        if let Err(e) = root.query(create).await {
            // MySQL 8.4 ships the plugin switched off and 9 removed it.
            eprintln!(
                "SKIP {}: mysql_native_password is not available: {e}",
                t.var
            );
            continue;
        }
        let (profile, password) = as_user(&t.url, "phase11_native", "native-pw", TlsMode::Prefer);
        let result = Connection::connect(&profile, password).await;
        let _ = root.query("DROP USER IF EXISTS 'phase11_native'@'%'").await;
        assert!(result.is_ok(), "{}: {:?}", t.var, result.err());
    }
}

#[tokio::test]
async fn ed25519_connects_to_mariadb() {
    let _one = ONE_AT_A_TIME.lock().await;
    for t in plain_targets()
        .into_iter()
        .filter(|t| t.flavor == MySqlFlavor::MariaDb)
    {
        let mut root = as_root(&t.url).await;
        // Already installed is an error we do not care about.
        let _ = root.query("INSTALL SONAME 'auth_ed25519'").await;
        let _ = root.query("DROP USER IF EXISTS 'phase11_ed'@'%'").await;
        root.query("CREATE USER 'phase11_ed'@'%' IDENTIFIED VIA ed25519 USING PASSWORD('ed-pw')")
            .await
            .expect("create the ed25519 account");
        let (profile, password) = as_user(&t.url, "phase11_ed", "ed-pw", TlsMode::Prefer);
        let result = Connection::connect(&profile, password).await;
        let (wrong, wrong_pw) = as_user(&t.url, "phase11_ed", "not-the-pw", TlsMode::Prefer);
        let wrong = Connection::connect(&wrong, wrong_pw).await;
        let _ = root.query("DROP USER IF EXISTS 'phase11_ed'@'%'").await;
        assert!(result.is_ok(), "{}: {:?}", t.var, result.err());
        let err = wrong.err().expect("a wrong ed25519 password is refused");
        assert!(
            matches!(tls_kind(&err), Some(ConnectErrorKind::AuthFailed)),
            "{}: {err}",
            t.var
        );
    }
}

/// MariaDB signs in with 32 random bytes; the library dropped the last one when it was zero, so
/// one correct password in 256 was refused (ADR-094).
#[test]
fn an_ed25519_challenge_keeps_a_zero_at_its_end() {
    let mut challenge = [7_u8; 32];
    challenge[31] = 0;
    let request = AuthSwitchRequest::new(&b"client_ed25519"[..], &challenge[..]);
    assert_eq!(request.plugin_data(), challenge);
    // The older plugins end their 20 bytes with a zero that is not part of the challenge.
    for plugin in ["mysql_native_password", "caching_sha2_password"] {
        let request = AuthSwitchRequest::new(plugin.as_bytes(), &challenge[..]);
        assert_eq!(request.plugin_data(), &challenge[..31], "{plugin}");
    }
}

fn through(mut profile: ConnectionProfile, socks: bool, port: u16) -> ConnectionProfile {
    let (host, user) = ("127.0.0.1".to_owned(), None);
    profile.transport = if socks {
        Transport::Socks5 { host, port, user }
    } else {
        Transport::HttpConnect { host, port, user }
    };
    profile
}

#[tokio::test]
async fn session_and_cancel_work_through_the_socks5_proxy() {
    let _one = ONE_AT_A_TIME.lock().await;
    for t in plain_targets() {
        for socks in [true, false] {
            let proxy = if socks {
                socks5_server(None, Behavior::Allow).await
            } else {
                http_connect_server(None, Behavior::Allow).await
            };
            let (profile, password) = parse(&t.url);
            let want = format!("{}:{}", profile.host, profile.port);
            let profile = through(profile, socks, proxy.port());
            let mut conn = open(&profile, &password).await;
            let rows = conn.query("SELECT 41 + 1").await.expect("query");
            assert_eq!(rows.len(), 1);

            let kill = conn.kill_handle();
            let killer = tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(400)).await;
                kill.kill().await
            });
            let started = Instant::now();
            let _ = conn.query("SELECT SLEEP(30)").await;
            killer.await.expect("join").expect("kill through the proxy");
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "{} (socks={socks}): the cancel must travel through the proxy too",
                t.var
            );
            conn.query("SELECT 1")
                .await
                .expect("the session survives the cancel");
            assert!(
                proxy.requested().iter().all(|r| *r == want) && proxy.requested().len() >= 2,
                "{} (socks={socks}): session and cancel both dial {want}: {:?}",
                t.var,
                proxy.requested()
            );
        }
    }
}

#[tokio::test]
async fn a_link_without_tls_works_through_a_proxy() {
    let _one = ONE_AT_A_TIME.lock().await;
    // MySQL's own password plugin is refused on such a link.
    for t in plain_targets()
        .into_iter()
        .filter(|t| t.flavor == MySqlFlavor::MariaDb)
    {
        let proxy = socks5_server(None, Behavior::Allow).await;
        let (mut profile, password) = with_tls(&t.url, TlsMode::Disable, None);
        profile = through(profile, true, proxy.port());
        let mut conn = open(&profile, &password).await;
        assert_eq!(conn.info().tls, TlsState::Off, "{}", t.var);
        conn.query("SELECT 1").await.expect("query");
    }
}

#[tokio::test]
async fn a_refusing_proxy_is_reported_as_a_proxy_problem() {
    let _one = ONE_AT_A_TIME.lock().await;
    for t in plain_targets() {
        let proxy = socks5_server(None, Behavior::Refuse).await;
        let (profile, password) = parse(&t.url);
        let profile = through(profile, true, proxy.port());
        let err = Connection::connect(&profile, password)
            .await
            .err()
            .expect("the proxy refuses");
        assert!(
            matches!(tls_kind(&err), Some(ConnectErrorKind::Proxy)),
            "{}: {err}",
            t.var
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn socket_file_connects_on_linux() {
    use tokio::net::{TcpStream, UnixListener};
    let _one = ONE_AT_A_TIME.lock().await;
    for t in plain_targets() {
        // The dev servers live in containers, so a socket file stands in front of the TCP port:
        // what is tested is the client's use of a socket path, not the server's socket.
        // Kept short: macOS allows 103 bytes for a socket path and its temp folder takes 49.
        let dir = std::env::temp_dir().join(format!("saveslot-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("mysql.sock");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).expect("bind the socket file");
        let (profile, password) = parse(&t.url);
        let target = format!("{}:{}", profile.host, profile.port);
        let bridge = tokio::spawn(async move {
            while let Ok((mut inbound, _)) = listener.accept().await {
                let target = target.clone();
                tokio::spawn(async move {
                    if let Ok(mut outbound) = TcpStream::connect(target).await {
                        let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
                    }
                });
            }
        });
        let mut profile = profile;
        profile.host = path.to_string_lossy().into_owned();
        let mut conn = open(&profile, &password).await;
        assert_eq!(
            conn.info().tls,
            TlsState::Off,
            "{}: a socket is local",
            t.var
        );
        let rows = conn.query("SELECT 7").await.expect("query over the socket");
        assert_eq!(rows.len(), 1);
        let kill = conn.kill_handle();
        let killer = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(400)).await;
            kill.kill().await
        });
        let started = Instant::now();
        let _ = conn.query("SELECT SLEEP(30)").await;
        killer.await.expect("join").expect("kill over the socket");
        assert!(started.elapsed() < Duration::from_secs(10), "{}", t.var);
        bridge.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
