//! Opening a session: connect, initialise, learn what the server is, and stop a running statement.

use std::time::Duration;

use async_trait::async_trait;
use mysql_async::prelude::Queryable;
use saveslot_core::{
    Capabilities, ConnectErrorKind, ConnectionProfile, EngineKind, MySqlFlavor, MySqlServerInfo,
    OPT_MYSQL_ALLOW_RSA_EXCHANGE, OPT_STATEMENT_TIMEOUT_MS, Secret, ServerInfo, TlsState,
    capabilities_for_version, flavor_from_version,
};

use crate::error::{ER_NO_SUCH_THREAD, MySqlError};
use crate::link::{
    Endpoint, Route, handshake_plugin_refusal, peek_auth_plugin, refuses_plain_password_exchange,
    tls_plan,
};
use crate::value::{Column, value_to_text};

/// The statements session initialisation needs, so its order and failure handling can be tested
/// without a server.
#[async_trait]
pub trait InitExec: Send {
    async fn execute(&mut self, sql: &str) -> Result<(), MySqlError>;
    /// The first row of a query, every value as text.
    async fn first_row(&mut self, sql: &str) -> Result<Vec<Option<String>>, MySqlError>;
}

/// What initialisation learned about the server and the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitFacts {
    pub mysql: MySqlServerInfo,
    pub version_string: String,
    pub current_user: String,
    pub current_database: String,
    /// The server accepts `LOAD DATA LOCAL INFILE`.
    pub local_infile: bool,
}

/// Session setup, in this order, failing the connect on any error: the character set and the
/// time zone first (so every value is read the same way whatever the server default), then what
/// the server is, then the read-only guard, then the statement timeout.
pub async fn init_session(
    exec: &mut dyn InitExec,
    profile: &ConnectionProfile,
) -> Result<InitFacts, MySqlError> {
    exec.execute("SET NAMES utf8mb4").await?;
    exec.execute("SET time_zone = '+00:00'").await?;
    let row = exec
        .first_row(
            "SELECT @@version, @@sql_mode, @@lower_case_table_names, @@character_set_server, USER(), DATABASE(), @@local_infile",
        )
        .await?;
    let get = |i: usize| row.get(i).cloned().flatten();
    let version_string =
        get(0).ok_or_else(|| MySqlError::Protocol("the server sent no version".into()))?;
    let lower_case_table_names = get(2)
        .and_then(|v| v.parse::<u8>().ok())
        .ok_or_else(|| MySqlError::Protocol("lower_case_table_names is not a number".into()))?;
    let mysql = MySqlServerInfo {
        flavor: flavor_from_version(&version_string),
        sql_mode: get(1).unwrap_or_default(),
        lower_case_table_names,
        character_set_server: get(3).unwrap_or_default(),
    };
    if profile.read_only {
        // Fail closed: a profile that promises read-only never runs without the server enforcing it.
        exec.execute("SET SESSION TRANSACTION READ ONLY")
            .await
            .map_err(|e| MySqlError::ReadOnlyNotApplied(e.to_string()))?;
    }
    let timeout_ms: u64 = profile
        .options
        .get(OPT_STATEMENT_TIMEOUT_MS)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if timeout_ms > 0 {
        // MySQL's variable is in milliseconds and covers read-only SELECTs only; MariaDB's is in
        // seconds and covers every statement (ADR-082).
        exec.execute(&match mysql.flavor {
            MySqlFlavor::MySql => format!("SET SESSION max_execution_time = {timeout_ms}"),
            MySqlFlavor::MariaDb => {
                format!(
                    "SET SESSION max_statement_time = {}.{:03}",
                    timeout_ms / 1000,
                    timeout_ms % 1000
                )
            }
        })
        .await?;
    }
    Ok(InitFacts {
        mysql,
        version_string,
        current_user: get(4).unwrap_or_default(),
        current_database: get(5).unwrap_or_default(),
        local_infile: get(6).as_deref() == Some("1"),
    })
}

/// The dotted version out of `@@version` (`11.8.2-MariaDB-ubu2404` becomes `11.8.2`).
fn server_version(version_string: &str) -> String {
    // MariaDB prefixes `5.5.5-` for replication compatibility.
    let v = version_string
        .strip_prefix("5.5.5-")
        .unwrap_or(version_string);
    let end = v
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(v.len());
    match v.get(..end).map(|n| n.trim_end_matches('.')) {
        Some(n) if !n.is_empty() => n.to_owned(),
        _ => v.to_owned(),
    }
}

pub struct Connection {
    pub(crate) conn: mysql_async::Conn,
    info: ServerInfo,
    id: u64,
    kill: KillHandle,
    /// Keeps a proxied connection's local forwarder alive for as long as the session.
    _endpoint: Endpoint,
}

/// Stops the statement running on one session, over a side connection. Cheap to clone and free of
/// the session itself, so a cancel never waits behind the statement it wants to stop.
#[derive(Clone)]
pub struct KillHandle {
    profile: ConnectionProfile,
    password: Option<Secret>,
    id: u64,
}

impl KillHandle {
    /// Names the server the session is on, as its profile reaches it: connection ids are only
    /// unique within one server.
    pub fn server_key(&self) -> String {
        format!(
            "{}:{}:{:?}",
            self.profile.host, self.profile.port, self.profile.transport
        )
    }

    /// The server's id of the session this handle stops.
    pub fn connection_id(&self) -> u64 {
        self.id
    }

    pub async fn kill(&self) -> Result<(), MySqlError> {
        kill_query(&self.profile, self.password.clone(), self.id).await
    }

    /// Ends the whole session, not just its statement. For the failure tests of the apply path
    /// (a connection lost around `COMMIT`); nothing else closes another session's connection.
    pub async fn kill_connection(&self) -> Result<(), MySqlError> {
        kill_on_side(
            &self.profile,
            self.password.clone(),
            "KILL CONNECTION",
            self.id,
        )
        .await
    }
}

/// `InitExec` over a live driver connection.
struct DriverExec<'a>(&'a mut mysql_async::Conn);

#[async_trait]
impl InitExec for DriverExec<'_> {
    async fn execute(&mut self, sql: &str) -> Result<(), MySqlError> {
        self.0
            .query_drop(sql)
            .await
            .map_err(MySqlError::from_driver)
    }

    async fn first_row(&mut self, sql: &str) -> Result<Vec<Option<String>>, MySqlError> {
        let row: Option<mysql_async::Row> = self
            .0
            .query_first(sql)
            .await
            .map_err(MySqlError::from_driver)?;
        let plain = Column::plain();
        Ok(row.map_or_else(Vec::new, |mut r| {
            (0..r.len())
                .map(|i| {
                    r.take_opt::<mysql_async::Value, _>(i)
                        .and_then(Result::ok)
                        .and_then(|v| value_to_text(&plain, v))
                })
                .collect()
        }))
    }
}

impl Connection {
    /// Opens a session on the caller's tokio runtime and runs [`init_session`].
    pub async fn connect(
        profile: &ConnectionProfile,
        password: Option<Secret>,
    ) -> Result<Connection, MySqlError> {
        let opened = open_conn(profile, password.as_ref()).await?;
        let mut conn = opened.conn;
        let id = u64::from(conn.id());
        let facts = init_session(&mut DriverExec(&mut conn), profile).await?;
        // What the server says it negotiated, not what was asked for: an unencrypted link never
        // reports an encrypted one.
        let encrypted = DriverExec(&mut conn)
            .first_row("SHOW SESSION STATUS LIKE 'Ssl_cipher'")
            .await?
            .get(1)
            .cloned()
            .flatten()
            .is_some_and(|cipher| !cipher.is_empty());
        let engine = match facts.mysql.flavor {
            MySqlFlavor::MySql => EngineKind::MySql,
            MySqlFlavor::MariaDb => EngineKind::MariaDb,
        };
        let mut capabilities = capabilities_for_version(engine, &facts.version_string);
        if facts.local_infile {
            capabilities = capabilities | Capabilities::LOCAL_INFILE;
        }
        let info = ServerInfo {
            engine,
            capabilities,
            server_version: server_version(&facts.version_string),
            version_string: facts.version_string,
            current_user: facts.current_user,
            current_database: facts.current_database,
            tls: if encrypted { opened.tls } else { TlsState::Off },
            read_only: profile.read_only,
            mysql: Some(facts.mysql),
        };
        let kill = KillHandle {
            profile: profile.clone(),
            password,
            id,
        };
        Ok(Connection {
            conn,
            info,
            id,
            kill,
            _endpoint: opened.endpoint,
        })
    }

    pub fn kill_handle(&self) -> KillHandle {
        self.kill.clone()
    }

    /// Round trip of a protocol-level ping.
    pub async fn ping(&mut self) -> Result<Duration, MySqlError> {
        let started = std::time::Instant::now();
        self.conn.ping().await.map_err(MySqlError::from_driver)?;
        Ok(started.elapsed())
    }

    pub fn info(&self) -> &ServerInfo {
        &self.info
    }

    /// The server's id for this session: what `KILL QUERY` names.
    pub fn connection_id(&self) -> u64 {
        self.id
    }
}

/// A connection that is open, with what it took to open it.
struct Opened {
    conn: mysql_async::Conn,
    endpoint: Endpoint,
    /// What the TLS options of the attempt that succeeded are worth.
    tls: TlsState,
}

fn driver_opts(
    profile: &ConnectionProfile,
    password: Option<&Secret>,
    endpoint: &Endpoint,
    ssl: Option<mysql_async::SslOpts>,
) -> mysql_async::Opts {
    let builder = mysql_async::OptsBuilder::default()
        .ip_or_hostname(endpoint.host.clone())
        .tcp_port(endpoint.port)
        .user(Some(profile.user.clone()))
        .pass(password.map(|p| p.expose().to_owned()))
        .db_name((!profile.database.is_empty()).then(|| profile.database.clone()))
        .ssl_opts(ssl)
        // A socket is chosen explicitly by the profile, never guessed for "localhost".
        .prefer_socket(endpoint.socket.is_some())
        .socket(endpoint.socket.clone())
        .tcp_nodelay(true)
        // Report matched rows, not changed rows: the optimistic edit check counts what its
        // `WHERE` found, and a row rewritten with an equal value is not a conflict.
        .client_found_rows(true);
    builder.into()
}

/// The server has no TLS: what `prefer` falls back from.
fn server_lacks_tls(e: &mysql_async::Error) -> bool {
    matches!(
        e,
        mysql_async::Error::Driver(mysql_async::DriverError::NoClientSslFlagFromServer)
    )
}

/// Stops before a password goes over a link that is not encrypted, when the server will want it
/// encrypted with a key it sends over that same link.
async fn guard_plain_link(
    profile: &ConnectionProfile,
    password: Option<&Secret>,
    route: &Route,
) -> Result<(), MySqlError> {
    let allowed = profile
        .options
        .get(OPT_MYSQL_ALLOW_RSA_EXCHANGE)
        .is_some_and(|v| v == "true");
    let has_password = password.is_some_and(|p| !p.expose().is_empty());
    if !has_password || allowed {
        return Ok(());
    }
    // An endpoint of its own: a proxied one carries a single connection.
    let endpoint = route.open().await?;
    let plugin = peek_auth_plugin(&endpoint, profile.connect_timeout()).await;
    if refuses_plain_password_exchange(plugin.as_deref(), has_password, allowed) {
        return Err(MySqlError::Connect {
            kind: ConnectErrorKind::Other,
            details: handshake_plugin_refusal("caching_sha2_password"),
        });
    }
    Ok(())
}

async fn dial(
    profile: &ConnectionProfile,
    password: Option<&Secret>,
    endpoint: &Endpoint,
    ssl: Option<mysql_async::SslOpts>,
) -> Result<mysql_async::Conn, mysql_async::Error> {
    let opts = driver_opts(profile, password, endpoint, ssl);
    match tokio::time::timeout(profile.connect_timeout(), mysql_async::Conn::new(opts)).await {
        Ok(result) => result,
        Err(_) => Err(mysql_async::Error::Io(mysql_async::IoError::Io(
            std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "the server did not answer in time",
            ),
        ))),
    }
}

/// Reaches the server the way the profile says: route, TLS, and the check on plain links.
async fn open_conn(
    profile: &ConnectionProfile,
    password: Option<&Secret>,
) -> Result<Opened, MySqlError> {
    if !matches!(profile.engine, EngineKind::MySql | EngineKind::MariaDb) {
        return Err(MySqlError::Unsupported(
            "this profile is not a MySQL or MariaDB profile".into(),
        ));
    }
    let route = Route::of(profile)?;
    // A socket is local, and the driver treats it as secure.
    let mut plan = if route.is_socket() {
        tls_plan(
            &saveslot_core::TlsConfig {
                mode: saveslot_core::TlsMode::Disable,
                ..saveslot_core::TlsConfig::default()
            },
            None,
        )?
    } else {
        tls_plan(&profile.tls, route.certificate_name())?
    };
    if plan.ssl.is_none() {
        if !route.is_socket() {
            guard_plain_link(profile, password, &route).await?;
        }
        let endpoint = route.open().await?;
        let conn = dial(profile, password, &endpoint, None)
            .await
            .map_err(MySqlError::from_connect)?;
        return Ok(Opened {
            conn,
            endpoint,
            tls: TlsState::Off,
        });
    }
    let endpoint = route.open().await?;
    let attempt = dial(profile, password, &endpoint, plan.ssl.take()).await;
    match attempt {
        Ok(conn) => Ok(Opened {
            conn,
            endpoint,
            tls: plan.state,
        }),
        Err(e) if plan.fallback_to_plain && server_lacks_tls(&e) => {
            // `prefer` on a server without TLS. A proxied route needs a new tunnel for it.
            guard_plain_link(profile, password, &route).await?;
            let endpoint = route.open().await?;
            let conn = dial(profile, password, &endpoint, None)
                .await
                .map_err(MySqlError::from_connect)?;
            Ok(Opened {
                conn,
                endpoint,
                tls: TlsState::Off,
            })
        }
        Err(e) => Err(MySqlError::from_connect(e)),
    }
}

/// Stops the statement running on another session of the same server, over a side connection.
/// An id that no longer exists is not an error: there is nothing left to stop.
pub async fn kill_query(
    profile: &ConnectionProfile,
    password: Option<Secret>,
    connection_id: u64,
) -> Result<(), MySqlError> {
    kill_on_side(profile, password, "KILL QUERY", connection_id).await
}

async fn kill_on_side(
    profile: &ConnectionProfile,
    password: Option<Secret>,
    kill: &str,
    connection_id: u64,
) -> Result<(), MySqlError> {
    let opened = open_conn(profile, password.as_ref()).await?;
    // The endpoint must outlive the statement: dropping it closes a proxied connection.
    let _endpoint = opened.endpoint;
    let mut side = opened.conn;
    let killed = match side.query_drop(format!("{kill} {connection_id}")).await {
        Ok(()) => Ok(()),
        Err(mysql_async::Error::Server(e)) if e.code == ER_NO_SUCH_THREAD => Ok(()),
        Err(e) => Err(MySqlError::from_driver(e)),
    };
    let _ = side.disconnect().await;
    killed
}

#[cfg(test)]
mod tests {
    use super::*;
    use saveslot_core::{MySqlFlavor, OPT_STATEMENT_TIMEOUT_MS};

    /// Records every statement and answers the one `SELECT` with a canned row.
    struct Fake {
        ran: Vec<String>,
        reject: Option<&'static str>,
        version: &'static str,
    }

    #[async_trait]
    impl InitExec for Fake {
        async fn execute(&mut self, sql: &str) -> Result<(), MySqlError> {
            self.ran.push(sql.to_owned());
            if self.reject.is_some_and(|r| sql == r) {
                return Err(MySqlError::Server {
                    code: 1064,
                    sqlstate: "42000".into(),
                    message: "refused".into(),
                });
            }
            Ok(())
        }
        async fn first_row(&mut self, sql: &str) -> Result<Vec<Option<String>>, MySqlError> {
            self.ran.push(sql.to_owned());
            Ok([
                "8.4.3",
                "STRICT_TRANS_TABLES",
                "0",
                "utf8mb4",
                "app@%",
                "shop",
                "0",
            ]
            .iter()
            .enumerate()
            .map(|(i, v)| Some(if i == 0 { self.version } else { v }.to_owned()))
            .collect())
        }
    }

    fn fake(version: &'static str) -> Fake {
        Fake {
            ran: vec![],
            reject: None,
            version,
        }
    }

    fn profile(read_only: bool, timeout_ms: Option<&str>) -> ConnectionProfile {
        let (mut p, _) = ConnectionProfile::from_url("mysql://app@localhost/shop").expect("url");
        p.read_only = read_only;
        if let Some(ms) = timeout_ms {
            p.options.insert(OPT_STATEMENT_TIMEOUT_MS.into(), ms.into());
        }
        p
    }

    #[tokio::test]
    async fn init_runs_the_statements_in_the_documented_order() {
        let mut f = fake("8.4.3");
        let facts = init_session(&mut f, &profile(true, Some("2500")))
            .await
            .expect("init");
        assert_eq!(f.ran.len(), 5, "{:?}", f.ran);
        assert_eq!(f.ran[0], "SET NAMES utf8mb4");
        assert_eq!(f.ran[1], "SET time_zone = '+00:00'");
        assert!(
            f.ran[2].starts_with("SELECT @@version, @@sql_mode, @@lower_case_table_names"),
            "{}",
            f.ran[2]
        );
        assert_eq!(f.ran[3], "SET SESSION TRANSACTION READ ONLY");
        assert_eq!(f.ran[4], "SET SESSION max_execution_time = 2500");
        assert_eq!(facts.mysql.flavor, MySqlFlavor::MySql);
        assert_eq!(facts.mysql.sql_mode, "STRICT_TRANS_TABLES");
        assert_eq!(
            (facts.current_user.as_str(), facts.current_database.as_str()),
            ("app@%", "shop")
        );
    }

    #[tokio::test]
    async fn read_only_failure_fails_the_connect() {
        let mut f = fake("8.4.3");
        f.reject = Some("SET SESSION TRANSACTION READ ONLY");
        let err = init_session(&mut f, &profile(true, Some("1000")))
            .await
            .expect_err("must fail");
        assert!(matches!(err, MySqlError::ReadOnlyNotApplied(_)), "{err:?}");
        // The three statements before it ran, in order, and nothing ran after the failure.
        assert_eq!(f.ran.len(), 4, "{:?}", f.ran);
        assert_eq!(f.ran[0], "SET NAMES utf8mb4");
        assert_eq!(f.ran[1], "SET time_zone = '+00:00'");
    }

    #[tokio::test]
    async fn a_writable_profile_without_a_timeout_sets_neither() {
        let mut f = fake("8.4.3");
        init_session(&mut f, &profile(false, None))
            .await
            .expect("init");
        assert_eq!(f.ran.len(), 3, "{:?}", f.ran);
    }

    #[tokio::test]
    async fn the_flavour_comes_from_the_version_and_picks_the_timeout_variable() {
        let mut f = fake("11.8.2-MariaDB-ubu2404");
        let facts = init_session(&mut f, &profile(false, Some("2500")))
            .await
            .expect("init");
        assert_eq!(facts.mysql.flavor, MySqlFlavor::MariaDb);
        assert_eq!(
            f.ran.last().map(String::as_str),
            Some("SET SESSION max_statement_time = 2.500")
        );
    }

    #[tokio::test]
    async fn a_failed_setup_statement_fails_the_connect_with_its_own_error() {
        let mut f = fake("8.4.3");
        f.reject = Some("SET NAMES utf8mb4");
        let err = init_session(&mut f, &profile(false, None))
            .await
            .expect_err("must fail");
        assert!(
            matches!(err, MySqlError::Server { code: 1064, .. }),
            "{err:?}"
        );
        assert_eq!(f.ran.len(), 1);
    }

    #[test]
    fn the_server_version_is_the_dotted_number() {
        assert_eq!(server_version("8.4.3"), "8.4.3");
        assert_eq!(server_version("9.1.0-commercial"), "9.1.0");
        assert_eq!(server_version("11.8.2-MariaDB-ubu2404"), "11.8.2");
        assert_eq!(server_version("5.5.5-10.11.6-MariaDB-log"), "10.11.6");
        assert_eq!(server_version("garbage"), "garbage");
    }
}
