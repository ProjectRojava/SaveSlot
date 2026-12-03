//! Session actor + handle (design §6.3). The handle's futures await only `tokio::sync`
//! primitives, which are executor-agnostic, so GPUI can poll them on its own executor.

use std::sync::Arc;
use std::time::{Duration, Instant};

use saveslot_core::{
    Cell, ColumnMeta, ConnectErrorKind, ConnectionProfile, CoreError, DbError, ResultSet, Secret,
    ServerFlavor, ServerInfo, TlsMode, TlsState,
};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio_postgres::config::SslMode;
use tokio_postgres::{CancelToken, Client, NoTls, SimpleQueryMessage};

use crate::DriverRuntime;
use crate::classify::{classify_sqlstate, connect_error};
use crate::tls::{RustlsConnector, client_config};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    Idle,
    Busy,
    /// The connection is gone (server stopped, network drop).
    Broken,
}

type Reply<T> = oneshot::Sender<Result<T, CoreError>>;

enum Command {
    Ping {
        reply: Reply<Duration>,
    },
    Query {
        sql: String,
        max_rows: usize,
        timeout: Option<Duration>,
        reply: Reply<Arc<ResultSet>>,
    },
    /// Parameterised query (`$n` placeholders bound as text); every column must be cast to text.
    Params {
        sql: String,
        params: Vec<String>,
        reply: Reply<Arc<ResultSet>>,
    },
    /// Fake-session only: sleep then reply with one row (used by the UI demo and tests).
    Sleep {
        dur: Duration,
        reply: Reply<Arc<ResultSet>>,
    },
    Close,
}

/// Aborts the wrapped task when dropped: dropping a GPUI task that awaits a connect also stops
/// the connect future on the driver runtime.
struct AbortOnDrop(JoinHandle<()>);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[derive(Clone)]
enum Canceller {
    None,
    Plain(CancelToken),
    Tls(CancelToken, RustlsConnector),
}

/// Cheap, cloneable handle to a session actor running on the [`DriverRuntime`].
/// When the last handle is dropped the actor stops and the connection closes.
#[derive(Clone)]
pub struct SessionHandle {
    tx: mpsc::Sender<Command>,
    cancel: Canceller,
    state: watch::Receiver<SessionState>,
    info: Arc<ServerInfo>,
}

impl SessionHandle {
    /// Connect, run session init and detect the server flavor. Dropping the returned future
    /// aborts the connection attempt.
    pub async fn connect(
        rt: &DriverRuntime,
        profile: &ConnectionProfile,
        password: Option<Secret>,
    ) -> Result<Self, CoreError> {
        let profile = profile.clone();
        let (tx_res, rx_res) = oneshot::channel();
        // The connect needs the tokio reactor, so it runs on the driver runtime; the caller only
        // awaits a oneshot.
        let join = rt.spawn(async move {
            let _ = tx_res.send(Self::connect_inner(profile, password).await);
        });
        let _guard = AbortOnDrop(join);
        rx_res.await.map_err(|_| CoreError::Cancelled)?
    }

    async fn connect_inner(
        profile: ConnectionProfile,
        password: Option<Secret>,
    ) -> Result<Self, CoreError> {
        let timeout = profile.connect_timeout();
        match tokio::time::timeout(timeout, Self::connect_untimed(&profile, password)).await {
            Ok(r) => r,
            Err(_) => Err(CoreError::Connect {
                kind: ConnectErrorKind::Timeout,
                details: format!(
                    "no response from {}:{} within {}s",
                    profile.host,
                    profile.port,
                    timeout.as_secs()
                ),
            }),
        }
    }

    async fn connect_untimed(
        profile: &ConnectionProfile,
        password: Option<Secret>,
    ) -> Result<Self, CoreError> {
        profile.validate()?;
        let mut cfg = tokio_postgres::Config::new();
        cfg.host(&profile.host)
            .port(profile.port)
            .user(&profile.user)
            .dbname(&profile.database)
            .application_name("SaveSlot")
            .connect_timeout(profile.connect_timeout());
        if let Some(pw) = &password {
            cfg.password(pw.expose());
        }
        if let Some(opts) = profile.options.get("options") {
            cfg.options(opts);
        }
        cfg.ssl_mode(match profile.tls.mode {
            TlsMode::Disable => SslMode::Disable,
            TlsMode::Prefer => SslMode::Prefer,
            _ => SslMode::Require,
        });

        let (client, cancel, tls_state, state_tx, state_rx);
        let (st_tx, st_rx) = watch::channel(SessionState::Idle);
        state_tx = Arc::new(st_tx);
        state_rx = st_rx;
        if profile.tls.mode == TlsMode::Disable {
            let (c, conn) = cfg.connect(NoTls).await.map_err(|e| connect_error(&e))?;
            spawn_connection(conn, state_tx.clone());
            cancel = Canceller::Plain(c.cancel_token());
            client = c;
            tls_state = TlsState::Off;
        } else {
            let connector = RustlsConnector::new(client_config(&profile.tls)?);
            let (c, conn) = cfg
                .connect(connector.clone())
                .await
                .map_err(|e| connect_error(&e))?;
            spawn_connection(conn, state_tx.clone());
            tls_state = if !connector.handshaken() {
                TlsState::Off
            } else if profile.tls.mode.verifies() {
                TlsState::Verified
            } else {
                TlsState::Unverified
            };
            cancel = Canceller::Tls(c.cancel_token(), connector);
            client = c;
        }

        init_session(&client, profile.read_only)
            .await
            .map_err(as_connect_error)?;
        let info = Arc::new(
            detect_info(&client, tls_state, profile.read_only)
                .await
                .map_err(as_connect_error)?,
        );

        let (tx, mut rx) = mpsc::channel::<Command>(16);
        tokio::spawn(async move {
            while let Some(cmd) = rx.recv().await {
                match cmd {
                    Command::Ping { reply } => {
                        let t = Instant::now();
                        let r = client
                            .simple_query("")
                            .await
                            .map(|_| t.elapsed())
                            .map_err(|e| to_core(&e));
                        let _ = reply.send(r);
                    }
                    Command::Query {
                        sql,
                        max_rows,
                        timeout,
                        reply,
                    } => {
                        let _ = state_tx.send(SessionState::Busy);
                        // Per-request timeout (off unless the caller asks). The statement may keep
                        // running server-side; callers can follow up with `cancel`.
                        let res = match timeout {
                            Some(d) => tokio::time::timeout(d, run_query(&client, &sql, max_rows))
                                .await
                                .unwrap_or(Err(CoreError::Timeout)),
                            None => run_query(&client, &sql, max_rows).await,
                        };
                        if *state_tx.borrow() == SessionState::Busy {
                            let _ = state_tx.send(SessionState::Idle);
                        }
                        // The requester may have been dropped; that is not an error.
                        let _ = reply.send(res);
                    }
                    Command::Params { sql, params, reply } => {
                        let _ = state_tx.send(SessionState::Busy);
                        let res = run_params(&client, &sql, &params).await;
                        if *state_tx.borrow() == SessionState::Busy {
                            let _ = state_tx.send(SessionState::Idle);
                        }
                        let _ = reply.send(res);
                    }
                    Command::Sleep { reply, .. } => {
                        let _ = reply.send(Err(CoreError::Invalid("not a fake session".into())));
                    }
                    Command::Close => break,
                }
            }
            // `client` drops here: the connection task ends and the socket closes.
        });
        Ok(Self {
            tx,
            cancel,
            state: state_rx,
            info,
        })
    }

    /// A session with no database behind it: `sleep` waits then answers. For UI demos/tests.
    pub fn fake(rt: &DriverRuntime) -> Self {
        let (tx, mut rx) = mpsc::channel::<Command>(16);
        let (_state_tx, state_rx) = watch::channel(SessionState::Idle);
        rt.spawn(async move {
            while let Some(cmd) = rx.recv().await {
                match cmd {
                    Command::Sleep { dur, reply } => {
                        tokio::time::sleep(dur).await;
                        let rs = ResultSet {
                            columns: vec![ColumnMeta {
                                name: "ok".into(),
                                type_oid: 25,
                                type_name: Some("text".into()),
                                origin: None,
                            }],
                            rows: vec![vec![Cell::text("fake")]],
                            ..Default::default()
                        };
                        let _ = reply.send(Ok(Arc::new(rs)));
                    }
                    Command::Query { reply, .. } => {
                        let _ = reply.send(Ok(Arc::new(ResultSet::default())));
                    }
                    Command::Ping { reply } => {
                        let _ = reply.send(Ok(Duration::ZERO));
                    }
                    Command::Params { reply, .. } => {
                        let _ = reply.send(Ok(Arc::new(ResultSet::default())));
                    }
                    Command::Close => break,
                }
            }
        });
        let info = Arc::new(ServerInfo {
            flavor: ServerFlavor::Postgres,
            version_string: "fake".into(),
            server_version: "0".into(),
            current_user: "fake".into(),
            current_database: "fake".into(),
            tls: TlsState::Off,
            read_only: false,
        });
        Self {
            tx,
            cancel: Canceller::None,
            state: state_rx,
            info,
        }
    }

    pub fn info(&self) -> &Arc<ServerInfo> {
        &self.info
    }

    pub fn state(&self) -> SessionState {
        *self.state.borrow()
    }

    /// A receiver for liveness changes. `changed().await` is executor-agnostic.
    pub fn watch_state(&self) -> watch::Receiver<SessionState> {
        self.state.clone()
    }

    /// Round-trip time of an empty statement.
    pub async fn ping(&self) -> Result<Duration, CoreError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(Command::Ping { reply })
            .await
            .map_err(|_| CoreError::SessionClosed)?;
        rx.await.map_err(|_| CoreError::SessionClosed)?
    }

    /// Run `sql`, returning at most `max_rows` rows (text values).
    pub async fn query(&self, sql: &str, max_rows: usize) -> Result<Arc<ResultSet>, CoreError> {
        self.query_timeout(sql, max_rows, None).await
    }

    /// Like [`query`](Self::query) with an optional per-request timeout (`CoreError::Timeout`).
    pub async fn query_timeout(
        &self,
        sql: &str,
        max_rows: usize,
        timeout: Option<Duration>,
    ) -> Result<Arc<ResultSet>, CoreError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(Command::Query {
                sql: sql.to_owned(),
                max_rows,
                timeout,
                reply,
            })
            .await
            .map_err(|_| CoreError::SessionClosed)?;
        rx.await.map_err(|_| CoreError::SessionClosed)?
    }

    /// Run a parameterised statement; every selected column must be `::text`.
    pub async fn query_params(
        &self,
        sql: &str,
        params: Vec<String>,
    ) -> Result<Arc<ResultSet>, CoreError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(Command::Params {
                sql: sql.to_owned(),
                params,
                reply,
            })
            .await
            .map_err(|_| CoreError::SessionClosed)?;
        rx.await.map_err(|_| CoreError::SessionClosed)?
    }

    pub async fn sleep(&self, dur: Duration) -> Result<Arc<ResultSet>, CoreError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(Command::Sleep { dur, reply })
            .await
            .map_err(|_| CoreError::SessionClosed)?;
        rx.await.map_err(|_| CoreError::SessionClosed)?
    }

    /// Out-of-band cancel over a separate socket; bypasses the command queue.
    /// The future is driven on `rt`, so it can be called (and awaited) from the UI thread.
    pub async fn cancel(&self, rt: &DriverRuntime) -> Result<(), CoreError> {
        let cancel = self.cancel.clone();
        let (tx, rx) = oneshot::channel();
        rt.spawn(async move {
            let r = match cancel {
                Canceller::None => Ok(()),
                Canceller::Plain(t) => t.cancel_query(NoTls).await,
                Canceller::Tls(t, c) => t.cancel_query(c).await,
            };
            let _ = tx.send(r);
        });
        match rx.await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(to_core(&e)),
            Err(_) => Err(CoreError::SessionClosed),
        }
    }

    /// Ask the actor to stop (best effort, never blocks).
    pub fn close(&self) {
        let _ = self.tx.try_send(Command::Close);
    }
}

fn spawn_connection<S, T>(
    conn: tokio_postgres::Connection<S, T>,
    state: Arc<watch::Sender<SessionState>>,
) where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        if let Err(e) = conn.await {
            tracing::warn!(error = %e, "connection ended");
        }
        let _ = state.send(SessionState::Broken);
    });
}

/// During connect, a server error such as "database does not exist" (CockroachDB reports it on the
/// first query rather than at login) is a classified connect failure, not a query error.
fn as_connect_error(e: CoreError) -> CoreError {
    match e {
        CoreError::Db(db) => match classify_sqlstate(&db.sqlstate) {
            ConnectErrorKind::Other => CoreError::Db(db),
            kind => CoreError::Connect {
                kind,
                details: format!("{} (SQLSTATE {})", db.message, db.sqlstate),
            },
        },
        other => other,
    }
}

/// Design §6.5. Each `SET` is tolerant (logged and skipped) except read-only enforcement.
async fn init_session(client: &Client, read_only: bool) -> Result<(), CoreError> {
    for set in [
        "SET application_name = 'SaveSlot'",
        "SET DateStyle = 'ISO, YMD'",
        "SET IntervalStyle = 'postgres'",
        "SET extra_float_digits = 3",
        "SET bytea_output = 'hex'",
        "SET TimeZone = 'UTC'",
    ] {
        if let Err(e) = client.simple_query(set).await {
            tracing::warn!(statement = set, error = %e, "session setting rejected; skipped");
        }
    }
    if read_only {
        client
            .simple_query("SET default_transaction_read_only = on")
            .await
            .map_err(|e| CoreError::Connect {
                kind: ConnectErrorKind::Other,
                details: format!("could not enforce read-only mode ({e}); refusing to connect"),
            })?;
    }
    Ok(())
}

async fn detect_info(
    client: &Client,
    tls: TlsState,
    read_only: bool,
) -> Result<ServerInfo, CoreError> {
    let rows = text_rows(client, "select version(), current_user, current_database()").await?;
    let row = rows
        .first()
        .ok_or_else(|| CoreError::Invalid("empty version() result".into()))?;
    let get = |i: usize| row.get(i).cloned().flatten().unwrap_or_default();
    // CockroachDB accepts a connection to a database that does not exist (errors only appear on
    // the first query), so check explicitly.
    let exists = text_rows(
        client,
        "select 1 from pg_catalog.pg_database where datname = current_database()",
    )
    .await?;
    if exists.is_empty() {
        return Err(CoreError::Connect {
            kind: ConnectErrorKind::DatabaseNotFound,
            details: format!("database \"{}\" does not exist", get(2)),
        });
    }
    let version_string = get(0);
    let flavor = if version_string.contains("CockroachDB") {
        ServerFlavor::Cockroach
    } else {
        ServerFlavor::Postgres
    };
    let server_version = match flavor {
        ServerFlavor::Cockroach => parse_crdb_version(&version_string),
        ServerFlavor::Postgres => text_rows(client, "SHOW server_version")
            .await
            .ok()
            .and_then(|r| r.first().and_then(|r| r.first().cloned().flatten()))
            .and_then(|v| v.split_whitespace().next().map(str::to_owned))
            .unwrap_or_else(|| parse_pg_version(&version_string)),
    };
    Ok(ServerInfo {
        flavor,
        version_string,
        server_version,
        current_user: get(1),
        current_database: get(2),
        tls,
        read_only,
    })
}

/// `CockroachDB CCL v26.4.0 (x86_64-pc-linux-gnu, ...)` -> `v26.4.0`
pub fn parse_crdb_version(s: &str) -> String {
    s.split_whitespace()
        .find(|w| w.starts_with('v') && w[1..].chars().next().is_some_and(|c| c.is_ascii_digit()))
        .unwrap_or("unknown")
        .to_owned()
}

/// `PostgreSQL 18.7 (Debian ...) on x86_64...` -> `18.7`
pub fn parse_pg_version(s: &str) -> String {
    s.split_whitespace().nth(1).unwrap_or("unknown").to_owned()
}

async fn text_rows(client: &Client, sql: &str) -> Result<Vec<Vec<Option<String>>>, CoreError> {
    let msgs = client.simple_query(sql).await.map_err(|e| to_core(&e))?;
    Ok(msgs
        .into_iter()
        .filter_map(|m| match m {
            SimpleQueryMessage::Row(r) => {
                Some((0..r.len()).map(|i| r.get(i).map(str::to_owned)).collect())
            }
            _ => None,
        })
        .collect())
}

async fn run_params(
    client: &Client,
    sql: &str,
    params: &[String],
) -> Result<Arc<ResultSet>, CoreError> {
    let refs: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = params
        .iter()
        .map(|p| p as &(dyn tokio_postgres::types::ToSql + Sync))
        .collect();
    let rows = client.query(sql, &refs).await.map_err(|e| to_core(&e))?;
    let mut rs = ResultSet::default();
    for row in &rows {
        if rs.columns.is_empty() {
            rs.columns = row
                .columns()
                .iter()
                .map(|c| ColumnMeta {
                    name: c.name().to_owned(),
                    type_oid: c.type_().oid(),
                    type_name: Some(c.type_().name().to_owned()),
                    origin: None,
                })
                .collect();
        }
        let mut cells = Vec::with_capacity(row.len());
        for i in 0..row.len() {
            let v: Option<String> = row.try_get(i).map_err(|e| to_core(&e))?;
            cells.push(v.map_or(Cell::Null, Cell::text));
        }
        rs.rows.push(cells);
    }
    Ok(Arc::new(rs))
}

async fn run_query(
    client: &Client,
    sql: &str,
    max_rows: usize,
) -> Result<Arc<ResultSet>, CoreError> {
    let msgs = client.simple_query(sql).await.map_err(|e| to_core(&e))?;
    let mut rs = ResultSet::default();
    for m in msgs {
        match m {
            SimpleQueryMessage::Row(row) => {
                if rs.columns.is_empty() {
                    rs.columns = row
                        .columns()
                        .iter()
                        .map(|c| ColumnMeta {
                            name: c.name().to_owned(),
                            type_oid: 0,
                            type_name: None,
                            origin: None,
                        })
                        .collect();
                }
                if rs.rows.len() >= max_rows {
                    rs.truncated = true;
                    continue;
                }
                rs.rows.push(
                    (0..row.len())
                        .map(|i| row.get(i).map_or(Cell::Null, Cell::text))
                        .collect(),
                );
            }
            SimpleQueryMessage::CommandComplete(n) => rs.command_tag = Some(format!("{n} rows")),
            _ => {}
        }
    }
    Ok(Arc::new(rs))
}

/// Convert a query-time error: server errors keep their diagnostics, others are classified.
fn to_core(e: &tokio_postgres::Error) -> CoreError {
    if let Some(db) = e.as_db_error() {
        return CoreError::from(DbError {
            sqlstate: db.code().code().to_owned(),
            severity: db.severity().to_owned(),
            message: db.message().to_owned(),
            detail: db.detail().map(str::to_owned),
            hint: db.hint().map(str::to_owned),
            position: match db.position() {
                Some(tokio_postgres::error::ErrorPosition::Original(p)) => Some(*p),
                _ => None,
            },
        });
    }
    connect_error(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_parsing() {
        assert_eq!(
            parse_crdb_version(
                "CockroachDB CCL v26.4.0 (x86_64-pc-linux-gnu, built 2026/11/10, go1.26.10)"
            ),
            "v26.4.0"
        );
        assert_eq!(
            parse_pg_version("PostgreSQL 18.7 (Debian 18.7-1) on x86_64"),
            "18.7"
        );
        assert_eq!(parse_crdb_version("garbage"), "unknown");
    }
}
