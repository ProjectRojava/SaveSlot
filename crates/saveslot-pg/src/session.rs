//! Session actor + handle (design §6.3). The handle's futures await only `tokio::sync`
//! primitives, which are executor-agnostic, so GPUI can poll them on its own executor.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use saveslot_core::{
    Cell, ColumnMeta, ConnectErrorKind, ConnectionProfile, CoreError, DbError, EngineKind,
    ResultSet, Secret, ServerInfo, TlsMode, TlsState, TxStatus,
};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio_postgres::config::SslMode;
use tokio_postgres::tls::MakeTlsConnect;
use tokio_postgres::{CancelToken, Client, NoTls, SimpleQueryMessage};

use crate::DriverRuntime;
use crate::addresses;
use crate::classify::{classify_sqlstate, connect_error};
use crate::exec::{NoticeQueue, exec_statement};
use crate::tls::{RustlsConnector, client_config};

pub(crate) mod ddl;
#[cfg(feature = "duckdb")]
mod duckdb;
mod embedded;
mod late_cancels;
mod mysql;
mod sqlite;
use late_cancels::LateCancels;
pub use sqlite::BackupProgress;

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
    /// Apply an edit plan atomically (see `apply.rs`).
    Apply {
        plan: saveslot_core::EditPlan,
        opts: saveslot_core::ApplyOptions,
        reply: oneshot::Sender<Result<saveslot_core::ApplyOutcome, saveslot_core::ApplyError>>,
    },
    /// Run a previewed schema change (see `schema_run.rs`).
    RunSchema {
        statements: Vec<saveslot_core::SchemaStatement>,
        atomic: bool,
        reply: oneshot::Sender<Result<saveslot_core::SchemaOutcome, saveslot_core::SchemaError>>,
    },
    /// Run one editor statement (bounded fetch, notices, transaction tracking).
    Exec {
        sql: String,
        binds: saveslot_core::Binds,
        opts: saveslot_core::ExecOptions,
        reply: oneshot::Sender<saveslot_core::ExecResult>,
    },
    /// Parameterised query (`$n` placeholders bound as text); every column must be cast to text.
    Params {
        sql: String,
        params: Vec<String>,
        reply: Reply<Arc<ResultSet>>,
    },
    /// Stream a row-returning statement to `out` in batches (see `stream.rs`).
    Stream {
        sql: String,
        /// Bound as text to `$1`, `$2`, … (filter-by-value conditions, ADR-037).
        params: Vec<String>,
        batch_rows: usize,
        snapshot: bool,
        out: mpsc::Sender<saveslot_core::StreamEvent>,
    },
    /// Fake-session only: sleep then reply with one row (used by the UI demo and tests).
    Sleep {
        dur: Duration,
        reply: Reply<Arc<ResultSet>>,
    },
    /// Load rows into a table: batches arrive on `rx` until finished or dropped (see `load.rs`).
    Load {
        spec: saveslot_core::load::LoadSpec,
        rx: mpsc::Receiver<crate::load::LoadMsg>,
        ready: oneshot::Sender<Result<(), CoreError>>,
    },
    /// Work for the engine of an embedded session; any other actor drops it (`SessionClosed`).
    Embedded(embedded::EmbeddedJob),
    /// Backup and restore on a SQLite session; any other actor drops it.
    Sqlite(sqlite::SqliteJob),
    /// Engine-specific work for a MySQL or MariaDB session; any other actor drops it.
    MySql(mysql::MySqlJob),
    Close,
}

/// A command and the mark its actor sets when it starts on it (ADR-080). The fields are private
/// to this module, so an actor (any engine's, present or future) can only reach the command
/// through [`open`](Envelope::open), which starts the step's clock.
mod envelope {
    pub(crate) struct Envelope {
        cmd: super::Command,
        started: Option<crate::timing::Mark>,
    }

    impl Envelope {
        pub(super) fn new(cmd: super::Command, started: Option<crate::timing::Mark>) -> Self {
            Self { cmd, started }
        }

        /// The command, with its start marked now: call it when taking the command off the queue.
        pub(super) fn open(self) -> super::Command {
            crate::timing::mark_started(&self.started);
            self.cmd
        }
    }
}
pub(crate) use envelope::Envelope;

/// Aborts the wrapped task when dropped: dropping a GPUI task that awaits a connect also stops
/// the connect future on the driver runtime.
struct AbortOnDrop(JoinHandle<()>);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// How to reach the server through a proxy: used to connect and again for every cancel request.
#[derive(Clone)]
pub(crate) struct ProxyDial {
    proxy: saveslot_net::ProxyConfig,
    host: String,
    port: u16,
    timeout: Duration,
}

impl ProxyDial {
    pub(crate) fn from_profile(p: &ConnectionProfile) -> Option<Self> {
        use saveslot_core::Transport;
        let (kind, host, port, user) = match &p.transport {
            Transport::Direct => return None,
            Transport::Socks5 { host, port, user } => {
                (saveslot_net::ProxyKind::Socks5, host, port, user)
            }
            Transport::HttpConnect { host, port, user } => {
                (saveslot_net::ProxyKind::HttpConnect, host, port, user)
            }
        };
        Some(Self {
            proxy: saveslot_net::ProxyConfig {
                kind,
                host: host.clone(),
                port: *port,
                user: user.clone(),
                password: p.proxy_password.as_ref().map(|s| s.expose().to_owned()),
            },
            host: p.host.clone(),
            port: p.port,
            timeout: p.connect_timeout(),
        })
    }

    pub(crate) async fn dial(&self) -> Result<tokio::net::TcpStream, CoreError> {
        saveslot_net::connect_via(&self.proxy, &self.host, self.port, self.timeout)
            .await
            .map_err(|e| CoreError::Connect {
                kind: ConnectErrorKind::Proxy,
                details: e.to_string(),
            })
    }
}

/// How a cancel request reaches the server.
#[derive(Clone)]
pub(crate) enum CancelRoute {
    /// The address the session itself is connected to.
    Address(std::net::SocketAddr, Duration),
    /// Through a proxy: a cancel needs its own tunnel.
    Proxy(ProxyDial),
    SocketFile,
}

/// Send a cancel request and wait until the server closes this connection. PostgreSQL has then
/// signalled the session; CockroachDB may not have acted on it yet ([`LateCancels`]).
/// `tokio_postgres` returns once the request is written, when the signal can still arrive after the
/// next statement began.
async fn cancel_over(
    stream: tokio::net::TcpStream,
    token: &CancelToken,
    host: &str,
    tls: Option<&RustlsConnector>,
) -> Result<(), CoreError> {
    use tokio::io::AsyncReadExt;
    let io_error = |e: std::io::Error| connect_error(&e);
    // A second handle on the same socket, because the driver consumes the first.
    let stream = stream.into_std().map_err(io_error)?;
    let watched = stream.try_clone().map_err(io_error)?;
    let mut watched = tokio::net::TcpStream::from_std(watched).map_err(io_error)?;
    let stream = tokio::net::TcpStream::from_std(stream).map_err(io_error)?;
    match tls {
        None => token.cancel_query_raw(stream, NoTls).await,
        Some(c) => {
            let connect =
                MakeTlsConnect::<tokio::net::TcpStream>::make_tls_connect(&mut c.clone(), host)
                    .map_err(|e| CoreError::Invalid(e.to_string()))?;
            token.cancel_query_raw(stream, connect).await
        }
    }
    .map_err(|e| to_core(&e))?;
    // Bounded: a proxy may keep its side open. An error means closed too.
    let closed = async { while watched.read(&mut [0; 64]).await.is_ok_and(|n| n > 0) {} };
    let _ = tokio::time::timeout(Duration::from_secs(2), closed).await;
    Ok(())
}

#[derive(Clone)]
pub(crate) struct PgCancel {
    token: CancelToken,
    route: CancelRoute,
    /// The server's name, for the certificate check.
    host: String,
    tls: Option<RustlsConnector>,
    /// CockroachDB only: the session's state and the cancels that may still reach it.
    late: Option<(watch::Receiver<SessionState>, Arc<LateCancels>)>,
}

impl PgCancel {
    async fn request(&self) -> Result<(), CoreError> {
        let Self {
            token,
            route,
            host,
            tls,
            ..
        } = self;
        let stream = match route {
            CancelRoute::Address(addr, timeout) => {
                tokio::time::timeout(*timeout, tokio::net::TcpStream::connect(addr))
                    .await
                    .unwrap_or_else(|_| Err(std::io::ErrorKind::TimedOut.into()))
                    .map_err(|e| connect_error(&e))?
            }
            CancelRoute::Proxy(dial) => dial.dial().await?,
            CancelRoute::SocketFile => {
                return match tls {
                    None => token.cancel_query(NoTls).await,
                    Some(c) => token.cancel_query(c.clone()).await,
                }
                .map_err(|e| to_core(&e));
            }
        };
        cancel_over(stream, token, host, tls.as_ref()).await
    }
}

#[derive(Clone)]
pub(crate) enum Canceller {
    /// PostgreSQL's cancel request, on a connection of its own.
    Pg(Box<PgCancel>),
    /// Flag polled by the fake session's long-running statements.
    Fake(Arc<AtomicBool>),
    /// `sqlite3_interrupt`: stops the statement running on the engine's thread.
    Sqlite(Arc<saveslot_sqlite::InterruptHandle>),
    /// Stops the statement running on a DuckDB session's thread.
    #[cfg(feature = "duckdb")]
    DuckDb(Arc<saveslot_duckdb::InterruptHandle>),
    /// `KILL QUERY` over a side connection, sent only while the session is busy.
    MySql(
        Arc<saveslot_mysql::KillHandle>,
        watch::Receiver<SessionState>,
    ),
    /// A DDL folder: there is never a statement to stop.
    NothingRuns,
}

impl Canceller {
    pub(crate) async fn fire(&self) -> Result<(), CoreError> {
        match self {
            Canceller::Pg(pg) => {
                let Some((state, late)) = &pg.late else {
                    return pg.request().await;
                };
                let busy = *state.borrow() == SessionState::Busy;
                if !late.sending(busy, Instant::now()) {
                    return Ok(());
                }
                let res = pg.request().await;
                late.closed(Instant::now());
                res
            }
            Canceller::Fake(f) => {
                f.store(true, Ordering::SeqCst);
                Ok(())
            }
            Canceller::Sqlite(h) => {
                h.interrupt();
                Ok(())
            }
            #[cfg(feature = "duckdb")]
            Canceller::DuckDb(h) => {
                h.interrupt();
                Ok(())
            }
            Canceller::MySql(kill, state) => Self::fire_mysql(kill, state).await,
            Canceller::NothingRuns => Ok(()),
        }
    }
}

/// A connection that is set up and ready.
pub(crate) struct Opened {
    pub client: Client,
    pub cancel: Canceller,
    pub info: ServerInfo,
    /// Drives the connection. It ends by itself once the client is dropped and nothing runs.
    pub connection: JoinHandle<()>,
}

/// Connect, run session init and detect the engine.
async fn open(
    profile: &ConnectionProfile,
    password: Option<Secret>,
    state_tx: Arc<watch::Sender<SessionState>>,
    on_message: impl FnMut(&tokio_postgres::error::DbError) + Send + 'static,
) -> Result<Opened, CoreError> {
    let (client, cancel, tls_state, connection) =
        raw_connect(profile, password, state_tx, on_message).await?;
    init_session(&client, profile)
        .await
        .map_err(as_connect_error)?;
    let info = detect_info(&client, tls_state, profile.read_only)
        .await
        .map_err(as_connect_error)?;
    Ok(Opened {
        client,
        cancel,
        info,
        connection,
    })
}

/// A connection like a session's, without the session: for a run that watches its messages.
pub(crate) async fn open_alone(
    profile: &ConnectionProfile,
    password: Option<Secret>,
    on_message: impl FnMut(&tokio_postgres::error::DbError) + Send + 'static,
) -> Result<Opened, CoreError> {
    let state = Arc::new(watch::channel(SessionState::Idle).0);
    in_time(profile, open(profile, password, state, on_message)).await
}

/// Give up after the profile's connect timeout.
async fn in_time<T>(
    profile: &ConnectionProfile,
    connect: impl Future<Output = Result<T, CoreError>>,
) -> Result<T, CoreError> {
    let timeout = profile.connect_timeout();
    tokio::time::timeout(timeout, connect)
        .await
        .unwrap_or_else(|_| {
            Err(CoreError::Connect {
                kind: ConnectErrorKind::Timeout,
                details: format!(
                    "no response from {}:{} within {}s",
                    profile.host,
                    profile.port,
                    timeout.as_secs()
                ),
            })
        })
}

/// Connect, spawn the connection task and return the client with its wire canceller.
async fn raw_connect(
    profile: &ConnectionProfile,
    password: Option<Secret>,
    state_tx: Arc<watch::Sender<SessionState>>,
    on_message: impl FnMut(&tokio_postgres::error::DbError) + Send + 'static,
) -> Result<(Client, Canceller, TlsState, JoinHandle<()>), CoreError> {
    profile.validate()?;
    let mut cfg = tokio_postgres::Config::new();
    cfg.host(&profile.host)
        .port(profile.port)
        .user(&profile.user)
        .dbname(&profile.database)
        .application_name("SaveSlot")
        .keepalives(true)
        .keepalives_idle(Duration::from_secs(60))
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
    let tls = match profile.tls.mode {
        TlsMode::Disable => None,
        _ => Some(RustlsConnector::new(client_config(&profile.tls)?)),
    };
    let (client, route, connection) = match (ProxyDial::from_profile(profile), &tls) {
        (None, None) => {
            let (c, conn, route) = addresses::connect(&cfg, profile, NoTls).await?;
            let task = spawn_connection(conn, state_tx, on_message);
            (c, route, task)
        }
        (None, Some(connector)) => {
            let (c, conn, route) = addresses::connect(&cfg, profile, connector.clone()).await?;
            let task = spawn_connection(conn, state_tx, on_message);
            (c, route, task)
        }
        (Some(d), None) => {
            let (c, conn) = cfg
                .connect_raw(d.dial().await?, NoTls)
                .await
                .map_err(|e| connect_error(&e))?;
            let task = spawn_connection(conn, state_tx, on_message);
            (c, CancelRoute::Proxy(d), task)
        }
        (Some(d), Some(connector)) => {
            let stream = d.dial().await?;
            let connect = MakeTlsConnect::<tokio::net::TcpStream>::make_tls_connect(
                &mut connector.clone(),
                &profile.host,
            )
            .map_err(|e| CoreError::Invalid(e.to_string()))?;
            let (c, conn) = cfg
                .connect_raw(stream, connect)
                .await
                .map_err(|e| connect_error(&e))?;
            let task = spawn_connection(conn, state_tx, on_message);
            (c, CancelRoute::Proxy(d), task)
        }
    };
    let tls_state = match &tls {
        Some(c) if c.handshaken() && profile.tls.mode.verifies() => TlsState::Verified,
        Some(c) if c.handshaken() => TlsState::Unverified,
        _ => TlsState::Off,
    };
    let cancel = Canceller::Pg(Box::new(PgCancel {
        token: client.cancel_token(),
        route,
        host: profile.host.clone(),
        tls,
        late: None,
    }));
    Ok((client, cancel, tls_state, connection))
}

/// Receiving end of [`SessionHandle::stream`]. Dropping it cancels the statement.
pub struct RowStream {
    rx: mpsc::Receiver<saveslot_core::StreamEvent>,
    /// Reports the stream when it ends, or as failed when it is dropped first (ADR-079).
    timer: Option<crate::timing::Timer>,
}

impl RowStream {
    /// The next event; after `Done` or `Failed` the stream is finished.
    pub async fn next(&mut self) -> saveslot_core::StreamEvent {
        use saveslot_core::StreamEvent;
        let ev = self
            .rx
            .recv()
            .await
            .unwrap_or(StreamEvent::Failed(CoreError::SessionClosed));
        match &ev {
            StreamEvent::Done => self.timer.take().map(|t| t.finish(true)),
            StreamEvent::Failed(_) => self.timer.take().map(|t| t.finish(false)),
            _ => None,
        };
        ev
    }
}

/// Counts the cancels in progress on a session. A cancel names the connection, not a statement, so
/// one still on its way would stop whatever runs next.
#[derive(Clone)]
struct CancelGate(Arc<watch::Sender<usize>>);

impl Default for CancelGate {
    fn default() -> Self {
        Self(Arc::new(watch::channel(0).0))
    }
}

impl CancelGate {
    /// Holds commands back until the returned guard is dropped.
    fn close(&self) -> ClosedGate {
        self.0.send_modify(|n| *n += 1);
        ClosedGate(self.clone())
    }

    async fn opened(&self) {
        // Fails only when the sender is gone, and `self` owns it.
        let _ = self.0.subscribe().wait_for(|n| *n == 0).await;
    }
}

struct ClosedGate(CancelGate);

impl Drop for ClosedGate {
    fn drop(&mut self) {
        self.0.0.send_modify(|n| *n -= 1);
    }
}

/// Cheap, cloneable handle to a session actor running on the [`DriverRuntime`].
/// When the last handle is dropped the actor stops and the connection closes.
#[derive(Clone)]
pub struct SessionHandle {
    tx: mpsc::Sender<Envelope>,
    cancel: Canceller,
    state: watch::Receiver<SessionState>,
    info: Arc<ServerInfo>,
    /// Transaction status after the last editor statement (`TxStatus::to_u8`).
    tx_status: Arc<AtomicU8>,
    /// Cancels in progress: commands are not queued until they end (ADR-092).
    cancels: CancelGate,
    /// Where and as what this clone reports its operations (ADR-079).
    timing: crate::timing::Timing,
    /// Set for a folder of DDL files, which has no server (see `ddl.rs`).
    folder: Option<ddl::Folder>,
}

impl SessionHandle {
    /// Connect, run session init and detect the engine. Dropping the returned future aborts the
    /// connection attempt. SQLite profiles open their file on a thread of their own (no runtime);
    /// DDL folders open no connection at all.
    pub async fn connect(
        rt: &DriverRuntime,
        profile: &ConnectionProfile,
        password: Option<Secret>,
    ) -> Result<Self, CoreError> {
        Self::connect_in(rt, profile, password, None).await
    }

    /// [`connect`](Self::connect), timed as a step of the user action `action` (ADR-080). The
    /// returned handle is not tagged: tag the clones that do the action's work.
    pub async fn connect_in(
        rt: &DriverRuntime,
        profile: &ConnectionProfile,
        password: Option<Secret>,
        action: Option<&saveslot_core::timing::ActionTag>,
    ) -> Result<Self, CoreError> {
        let timing = crate::timing::Timing {
            sink: rt.timing_sink(),
            connection: Arc::from(profile.name.as_str()),
            ..Default::default()
        };
        let timer = crate::timing::Timing {
            action: action.cloned(),
            ..timing.clone()
        }
        .start(
            saveslot_core::timing::OpKind::Connect,
            None,
            Default::default(),
        );
        let res = Self::connect_untracked(rt, profile, password).await;
        if let Some(t) = timer {
            t.finish(res.is_ok());
        }
        res.map(|mut s| {
            s.timing = timing;
            s
        })
    }

    async fn connect_untracked(
        rt: &DriverRuntime,
        profile: &ConnectionProfile,
        password: Option<Secret>,
    ) -> Result<Self, CoreError> {
        // First: such a profile has an engine and a host too, which must not be connected to.
        if profile.ddl.is_some() {
            return Self::connect_ddl(rt, profile).await;
        }
        if profile.engine == EngineKind::Sqlite {
            return Self::connect_sqlite(profile).await;
        }
        if matches!(profile.engine, EngineKind::MySql | EngineKind::MariaDb) {
            return Self::connect_mysql(rt, profile, password).await;
        }
        // Not left to the PostgreSQL connect below: the profile's host is only a default.
        if profile.engine == EngineKind::DuckDb {
            #[cfg(feature = "duckdb")]
            return Self::connect_duckdb(profile).await;
            #[cfg(not(feature = "duckdb"))]
            return Err(CoreError::Connect {
                kind: ConnectErrorKind::Other,
                details: "This build of SaveSlot has no DuckDB support.".into(),
            });
        }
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
        in_time(&profile, Self::connect_untimed(&profile, password)).await
    }

    async fn connect_untimed(
        profile: &ConnectionProfile,
        password: Option<Secret>,
    ) -> Result<Self, CoreError> {
        let notices: NoticeQueue = Arc::new(Mutex::new(Vec::new()));
        let (st_tx, state_rx) = watch::channel(SessionState::Idle);
        let state_tx = Arc::new(st_tx);
        let queue = notices.clone();
        // For the result of the statement they belong to.
        let on_message = move |n: &tokio_postgres::error::DbError| {
            let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
            if q.len() < 1_000 {
                q.push(saveslot_core::Notice {
                    severity: n.severity().to_owned(),
                    code: Some(n.code().code().to_owned()),
                    message: n.message().to_owned(),
                    detail: n.detail().map(str::to_owned),
                });
            }
        };
        let Opened {
            client,
            mut cancel,
            info,
            ..
        } = open(profile, password, state_tx.clone(), on_message).await?;
        let info = Arc::new(info);

        let (tx, mut rx) = mpsc::channel::<Envelope>(16);
        let tx_status = Arc::new(AtomicU8::new(0));
        let crdb = info.engine == EngineKind::Cockroach;
        let late = Arc::new(LateCancels::default());
        if crdb && let Canceller::Pg(pg) = &mut cancel {
            pg.late = Some((state_rx.clone(), late.clone()));
        }
        let (actor_tx_status, actor_cancel) = (tx_status.clone(), cancel.clone());
        let (caps, dialect) = (info.capabilities, saveslot_core::dialect_for(info.engine));
        let keepalive = (profile.session.keepalive_secs > 0)
            .then(|| Duration::from_secs(profile.session.keepalive_secs));
        tokio::spawn(async move {
            let mut tx_state = TxStatus::Idle;
            loop {
                // While idle, optionally ping so NATs, proxies and the server's own idle limits
                // see traffic. A session inside a transaction is left alone.
                let next = match keepalive {
                    Some(every) => tokio::select! {
                        c = rx.recv() => c,
                        () = tokio::time::sleep(every) => {
                            if tx_state == TxStatus::Idle {
                                let _ = client.simple_query("SELECT 1").await;
                            }
                            continue;
                        }
                    },
                    None => rx.recv().await,
                };
                let Some(envelope) = next else {
                    break;
                };
                // A cancel of an earlier statement may still arrive: let it find nothing to stop.
                // Busy, because a cancel sent from now on is meant for this command.
                if let Some(until) = late.take_quiet_until(Instant::now()) {
                    set_live_state(&state_tx, SessionState::Busy);
                    tokio::time::sleep_until(until.into()).await;
                }
                match envelope.open() {
                    Command::Exec {
                        sql,
                        binds,
                        opts,
                        reply,
                    } => {
                        set_live_state(&state_tx, SessionState::Busy);
                        let mut fut = std::pin::pin!(exec_statement(
                            &client,
                            crdb,
                            &notices,
                            &mut tx_state,
                            &sql,
                            &binds,
                            opts
                        ));
                        let mut timed_out = false;
                        let mut res = match opts.statement_timeout {
                            Some(d) => tokio::select! {
                                r = &mut fut => r,
                                _ = tokio::time::sleep(d) => {
                                    // Cancel server-side, then let the statement finish with 57014.
                                    timed_out = true;
                                    let _ = actor_cancel.fire().await;
                                    fut.await
                                }
                            },
                            None => fut.await,
                        };
                        if let saveslot_core::StatementOutcome::Error(e) = &res.outcome {
                            late.statement_failed(e);
                        }
                        if timed_out
                            && let saveslot_core::StatementOutcome::Error(e) = &mut res.outcome
                            && e.sqlstate == "57014"
                        {
                            e.message = format!(
                                "statement timeout: cancelled after {}s",
                                opts.statement_timeout.map_or(0, |d| d.as_secs())
                            );
                        }
                        actor_tx_status.store(res.tx.to_u8(), Ordering::SeqCst);
                        set_live_state(&state_tx, SessionState::Idle);
                        let _ = reply.send(res);
                    }
                    Command::Apply { plan, opts, reply } => {
                        set_live_state(&state_tx, SessionState::Busy);
                        let res = crate::apply::apply_plan(&client, crdb, &plan, opts).await;
                        set_live_state(&state_tx, SessionState::Idle);
                        let _ = reply.send(res);
                    }
                    Command::RunSchema {
                        statements,
                        atomic,
                        reply,
                    } => {
                        set_live_state(&state_tx, SessionState::Busy);
                        let res = crate::schema_run::run_schema(&client, &statements, atomic).await;
                        set_live_state(&state_tx, SessionState::Idle);
                        let _ = reply.send(res);
                    }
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
                        set_live_state(&state_tx, SessionState::Busy);
                        // Per-request timeout (off unless the caller asks). The statement may keep
                        // running server-side; callers can follow up with `cancel`.
                        let res = match timeout {
                            Some(d) => tokio::time::timeout(d, run_query(&client, &sql, max_rows))
                                .await
                                .unwrap_or(Err(CoreError::Timeout)),
                            None => run_query(&client, &sql, max_rows).await,
                        };
                        match &res {
                            Err(CoreError::Db(e)) => late.statement_failed(e),
                            Err(CoreError::Timeout) => late.statement_left_running(),
                            _ => {}
                        }
                        set_live_state(&state_tx, SessionState::Idle);
                        // The requester may have been dropped; that is not an error.
                        let _ = reply.send(res);
                    }
                    Command::Stream {
                        sql,
                        params,
                        batch_rows,
                        snapshot,
                        out,
                    } => {
                        set_live_state(&state_tx, SessionState::Busy);
                        crate::stream::run_stream(
                            &client,
                            crdb,
                            crate::stream::Statement {
                                sql: &sql,
                                params: &params,
                            },
                            batch_rows,
                            snapshot,
                            &out,
                            &actor_cancel,
                        )
                        .await;
                        set_live_state(&state_tx, SessionState::Idle);
                    }
                    Command::Params { sql, params, reply } => {
                        set_live_state(&state_tx, SessionState::Busy);
                        let res = run_params(&client, &sql, &params).await;
                        set_live_state(&state_tx, SessionState::Idle);
                        let _ = reply.send(res);
                    }
                    Command::Load { spec, rx, ready } => {
                        set_live_state(&state_tx, SessionState::Busy);
                        crate::load::run_load(&client, caps, dialect, spec, rx, ready).await;
                        set_live_state(&state_tx, SessionState::Idle);
                    }
                    Command::Sleep { reply, .. } => {
                        let _ = reply.send(Err(CoreError::Invalid("not a fake session".into())));
                    }
                    // Dropping the job drops its reply: the caller sees `SessionClosed`.
                    Command::Embedded(_) | Command::Sqlite(_) | Command::MySql(_) => {}
                    Command::Close => break,
                }
                // For a command that does not set it itself but had to wait above.
                set_live_state(&state_tx, SessionState::Idle);
            }
            // `client` drops here: the connection task ends and the socket closes.
        });
        Ok(Self {
            tx,
            cancel,
            state: state_rx,
            info,
            tx_status,
            cancels: CancelGate::default(),
            timing: Default::default(),
            folder: None,
        })
    }

    /// A session with no database behind it: `sleep` waits then answers. For UI demos/tests.
    pub fn fake(rt: &DriverRuntime) -> Self {
        let (tx, mut rx) = mpsc::channel::<Envelope>(16);
        let (_state_tx, state_rx) = watch::channel(SessionState::Idle);
        let cancelled = Arc::new(AtomicBool::new(false));
        let tx_status = Arc::new(AtomicU8::new(0));
        let (fake_cancelled, fake_tx) = (cancelled.clone(), tx_status.clone());
        rt.spawn(async move {
            // A transaction that has run "fail_at_commit" is refused at COMMIT, as a deferred
            // constraint would.
            let mut doomed = false;
            while let Some(envelope) = rx.recv().await {
                match envelope.open() {
                    Command::Apply { plan, reply, .. } => {
                        let _ = reply.send(Ok(saveslot_core::ApplyOutcome {
                            statements: plan.statements.len(),
                            attempts: 1,
                            inserted: vec![],
                        }));
                    }
                    Command::Exec { sql, reply, .. } => {
                        let started = Instant::now();
                        let lower = sql.to_lowercase();
                        fake_cancelled.store(false, Ordering::SeqCst);
                        // "sleep 300" waits (cancellable); "error" fails; begin/commit/rollback move the tx state.
                        doomed |= lower.contains("fail_at_commit");
                        let ms: u64 = lower
                            .split("sleep ")
                            .nth(1)
                            .and_then(|r| r.split_whitespace().next())
                            .and_then(|n| {
                                n.trim_matches(|c: char| !c.is_ascii_digit()).parse().ok()
                            })
                            .unwrap_or(0);
                        let mut cancelled = false;
                        for _ in 0..(ms / 10) {
                            if fake_cancelled.load(Ordering::SeqCst) {
                                cancelled = true;
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(10)).await;
                        }
                        let first = lower.split_whitespace().next().unwrap_or("");
                        let mut tx = TxStatus::from_u8(fake_tx.load(Ordering::SeqCst));
                        let outcome = if cancelled {
                            saveslot_core::StatementOutcome::Error(fake_error(
                                "57014",
                                "canceling statement due to user request",
                                None,
                            ))
                        } else if lower.contains("error") {
                            if tx == TxStatus::InTransaction {
                                tx = TxStatus::Failed;
                            }
                            saveslot_core::StatementOutcome::Error(fake_error(
                                "42601",
                                "syntax error at or near \"error\"",
                                Some(1),
                            ))
                        } else {
                            match first {
                                "begin" => {
                                    tx = TxStatus::InTransaction;
                                    saveslot_core::StatementOutcome::Command {
                                        tag: "BEGIN".into(),
                                        rows_affected: 0,
                                    }
                                }
                                "commit" if doomed && tx.is_open() => {
                                    doomed = false;
                                    tx = TxStatus::Idle;
                                    saveslot_core::StatementOutcome::Error(fake_error(
                                        "23503",
                                        "insert violates foreign key constraint",
                                        None,
                                    ))
                                }
                                "commit" | "rollback" => {
                                    // As the server does: COMMIT of a failed transaction rolls back.
                                    let tag = if tx == TxStatus::Failed {
                                        "ROLLBACK".into()
                                    } else {
                                        first.to_uppercase()
                                    };
                                    doomed = false;
                                    tx = TxStatus::Idle;
                                    saveslot_core::StatementOutcome::Command {
                                        tag,
                                        rows_affected: 0,
                                    }
                                }
                                "update" | "insert" | "delete" | "create" | "drop" | "alter" => {
                                    saveslot_core::StatementOutcome::Command {
                                        tag: saveslot_core::sql::command_tag(&sql, 1),
                                        rows_affected: 1,
                                    }
                                }
                                _ => saveslot_core::StatementOutcome::Rows(Arc::new(ResultSet {
                                    columns: vec![ColumnMeta {
                                        name: "ok".into(),
                                        type_oid: 25,
                                        type_name: Some("text".into()),
                                        origin: None,
                                    }],
                                    rows: vec![vec![Cell::text("fake")]],
                                    ..Default::default()
                                })),
                            }
                        };
                        fake_tx.store(tx.to_u8(), Ordering::SeqCst);
                        let _ = reply.send(saveslot_core::ExecResult {
                            outcome,
                            elapsed: started.elapsed(),
                            notices: vec![],
                            tx,
                        });
                    }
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
                    Command::Stream { out, .. } => {
                        let _ = out
                            .send(saveslot_core::StreamEvent::Failed(CoreError::Invalid(
                                "not a real session".into(),
                            )))
                            .await;
                    }
                    Command::Params { reply, .. } => {
                        let _ = reply.send(Ok(Arc::new(ResultSet::default())));
                    }
                    Command::Load { ready, .. } => {
                        let _ = ready.send(Err(CoreError::Invalid("not a real session".into())));
                    }
                    Command::RunSchema {
                        statements, reply, ..
                    } => {
                        let _ = reply.send(Ok(saveslot_core::SchemaOutcome {
                            statements: statements.len(),
                        }));
                    }
                    Command::Embedded(_) | Command::Sqlite(_) | Command::MySql(_) => {}
                    Command::Close => break,
                }
            }
        });
        let info = Arc::new(ServerInfo {
            engine: EngineKind::Postgres,
            capabilities: EngineKind::Postgres.capabilities(),
            version_string: "fake".into(),
            server_version: "0".into(),
            current_user: "fake".into(),
            current_database: "fake".into(),
            tls: TlsState::Off,
            read_only: false,
            mysql: None,
        });
        Self {
            tx,
            cancel: Canceller::Fake(cancelled),
            state: state_rx,
            info,
            tx_status,
            cancels: CancelGate::default(),
            timing: crate::timing::Timing {
                sink: rt.timing_sink(),
                connection: Arc::from("fake"),
                ..Default::default()
            },
            folder: None,
        }
    }

    /// A clone whose operations are reported as `kind` on `target` (a table or schema name) rather
    /// than as the command they are. A background flag already set is kept.
    pub fn labelled(&self, kind: saveslot_core::timing::OpKind, target: Option<&str>) -> Self {
        let mut s = self.clone();
        s.timing.label = Some((kind, target.map(Arc::from)));
        s
    }

    /// A clone whose operations are reported as background work: logged, never shown as the
    /// latest operation.
    pub fn background(&self) -> Self {
        let mut s = self.clone();
        s.timing.background = true;
        s
    }

    /// A clone whose operations are steps of the user action `tag` (ADR-080). Keep it for that
    /// action's work only: the handle it came from stays untagged.
    pub fn in_action(&self, tag: &saveslot_core::timing::ActionTag) -> Self {
        let mut s = self.clone();
        s.timing.action = Some(tag.clone());
        s
    }

    /// A clone whose operations are reported as the step `name` (*Read columns*) of whatever
    /// action they belong to. Like the other clones, keep it for that work only.
    pub fn step(&self, name: impl Into<Arc<str>>) -> Self {
        let mut s = self.clone();
        s.timing.step = Some(name.into());
        s
    }

    /// A clone that reports nothing: the statements inside an operation timed as a whole. Its
    /// commands share one start mark, which [`as_one`](Self::as_one) times from.
    pub(crate) fn untimed(&self) -> Self {
        let mut s = self.clone();
        s.timing.sink = None;
        s.timing.mark = Some(Default::default());
        s
    }

    /// Run `fut` as one operation: `kind` on `target`, however many statements it sends. Build
    /// `fut` on `quiet`, an [`untimed`](Self::untimed) clone of this handle, so they are not
    /// reported one by one and the operation is timed from the first one's start.
    pub(crate) async fn as_one<T, E>(
        &self,
        kind: saveslot_core::timing::OpKind,
        target: Option<&str>,
        quiet: &SessionHandle,
        fut: impl std::future::Future<Output = Result<T, E>>,
    ) -> Result<T, E> {
        let mark = quiet.timing.mark.clone().unwrap_or_default();
        let timer = self.labelled(kind, target).timing.start(kind, None, mark);
        let out = fut.await;
        if let Some(t) = timer {
            t.finish(out.is_ok());
        }
        out
    }

    /// Run the future `op` builds, reporting it as `kind` (or this clone's label) once it ends.
    /// `op` gets the start mark to send its command with.
    async fn timed<T, F: std::future::Future<Output = T>>(
        &self,
        kind: saveslot_core::timing::OpKind,
        sql: Option<&str>,
        ok: impl FnOnce(&T) -> bool,
        op: impl FnOnce(Option<crate::timing::Mark>) -> F,
    ) -> T {
        let (timer, mark) = self.start_timer(kind, sql);
        let out = op(mark).await;
        if let Some(t) = timer {
            t.finish(ok(&out));
        }
        out
    }

    /// A timer for one operation and the mark its command carries: this clone's shared mark when
    /// it is untimed, else a fresh one.
    fn start_timer(
        &self,
        kind: saveslot_core::timing::OpKind,
        sql: Option<&str>,
    ) -> (Option<crate::timing::Timer>, Option<crate::timing::Mark>) {
        if self.timing.mark.is_some() {
            return (None, self.timing.mark.clone());
        }
        let mark = crate::timing::Mark::default();
        match self.timing.start(kind, sql, mark.clone()) {
            Some(t) => (Some(t), Some(mark)),
            None => (None, None),
        }
    }

    /// Queue `cmd` for the actor, with the start mark it sets. `Err` when the actor is gone.
    async fn send(&self, cmd: Command, started: Option<crate::timing::Mark>) -> Result<(), ()> {
        self.cancels.opened().await;
        self.tx
            .send(Envelope::new(cmd, started))
            .await
            .map_err(|_| ())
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
        self.timed(
            saveslot_core::timing::OpKind::Ping,
            None,
            Result::is_ok,
            move |mark| async move {
                let (reply, rx) = oneshot::channel();
                self.send(Command::Ping { reply }, mark)
                    .await
                    .map_err(|_| CoreError::SessionClosed)?;
                rx.await.map_err(|_| CoreError::SessionClosed)?
            },
        )
        .await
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
        self.timed(
            saveslot_core::timing::OpKind::Query,
            Some(sql),
            Result::is_ok,
            move |mark| async move {
                let (reply, rx) = oneshot::channel();
                self.send(
                    Command::Query {
                        sql: sql.to_owned(),
                        max_rows,
                        timeout,
                        reply,
                    },
                    mark,
                )
                .await
                .map_err(|_| CoreError::SessionClosed)?;
                rx.await.map_err(|_| CoreError::SessionClosed)?
            },
        )
        .await
    }

    /// Stream a row-returning statement. Use a dedicated session: it stays busy until the stream
    /// ends, and a cancelled export leaves it unfit for reuse (close it afterwards).
    ///
    /// `snapshot` (CockroachDB only) reads a slightly stale, contention-free snapshot.
    pub async fn stream(
        &self,
        sql: &str,
        params: Vec<String>,
        batch_rows: usize,
        snapshot: bool,
    ) -> Result<RowStream, CoreError> {
        let (timer, mark) = self.start_timer(saveslot_core::timing::OpKind::Stream, Some(sql));
        let (out, rx) = mpsc::channel(2);
        self.send(
            Command::Stream {
                sql: sql.to_owned(),
                params,
                batch_rows,
                snapshot,
                out,
            },
            mark,
        )
        .await
        .map_err(|_| CoreError::SessionClosed)?;
        Ok(RowStream { rx, timer })
    }

    /// Run one editor statement: bounded row fetch, command tag, notices, transaction status.
    pub async fn execute(
        &self,
        sql: &str,
        opts: saveslot_core::ExecOptions,
    ) -> Result<saveslot_core::ExecResult, CoreError> {
        self.execute_bound(sql, saveslot_core::Binds::default(), opts)
            .await
    }

    /// Like [`execute`](Self::execute) for a statement with `$1…` placeholders bound to `binds`
    /// (ADR-029): the values never become part of the statement text.
    pub async fn execute_bound(
        &self,
        sql: &str,
        binds: saveslot_core::Binds,
        opts: saveslot_core::ExecOptions,
    ) -> Result<saveslot_core::ExecResult, CoreError> {
        self.timed(
            saveslot_core::timing::OpKind::Statement,
            Some(sql),
            |r: &Result<saveslot_core::ExecResult, CoreError>| {
                r.as_ref()
                    .is_ok_and(|e| !matches!(e.outcome, saveslot_core::StatementOutcome::Error(_)))
            },
            move |mark| async move {
                let (reply, rx) = oneshot::channel();
                self.send(
                    Command::Exec {
                        sql: sql.to_owned(),
                        binds,
                        opts,
                        reply,
                    },
                    mark,
                )
                .await
                .map_err(|_| CoreError::SessionClosed)?;
                rx.await.map_err(|_| CoreError::SessionClosed)
            },
        )
        .await
    }

    /// Apply buffered edits in one transaction. Refuses read-only sessions before `BEGIN`.
    #[allow(clippy::result_large_err)]
    pub async fn apply(
        &self,
        plan: saveslot_core::EditPlan,
        opts: saveslot_core::ApplyOptions,
    ) -> Result<saveslot_core::ApplyOutcome, saveslot_core::ApplyError> {
        self.timed(
            saveslot_core::timing::OpKind::ApplyChanges,
            None,
            Result::is_ok,
            move |mark| async move {
                if let Some(why) = self.why_nothing_runs() {
                    return Err(saveslot_core::ApplyError::Session(why));
                }
                if self.info().read_only {
                    return Err(saveslot_core::ApplyError::ReadOnly);
                }
                let (reply, rx) = oneshot::channel();
                self.send(Command::Apply { plan, opts, reply }, mark)
                    .await
                    .map_err(|_| {
                        saveslot_core::ApplyError::Session("the session is closed".into())
                    })?;
                rx.await.map_err(|_| {
                    saveslot_core::ApplyError::Session("the session is closed".into())
                })?
            },
        )
        .await
    }

    /// Run a previewed schema change: exactly these statements (ADR-059). All or nothing where
    /// [`saveslot_core::runs_in_one_transaction`] says so, one by one otherwise. Refuses
    /// read-only sessions and sessions with a transaction open before anything is sent.
    #[allow(clippy::result_large_err)]
    pub async fn run_schema(
        &self,
        statements: Vec<saveslot_core::SchemaStatement>,
    ) -> Result<saveslot_core::SchemaOutcome, saveslot_core::SchemaError> {
        self.timed(
            saveslot_core::timing::OpKind::SchemaChange,
            None,
            Result::is_ok,
            move |mark| async move {
                use saveslot_core::SchemaError;
                if let Some(why) = self.why_nothing_runs() {
                    return Err(SchemaError::Session(why));
                }
                if self.info().read_only {
                    return Err(SchemaError::ReadOnly);
                }
                if self.tx_status() != TxStatus::Idle {
                    return Err(SchemaError::Session(
                        "a transaction is open on this session: commit or roll it back first"
                            .into(),
                    ));
                }
                let atomic =
                    saveslot_core::runs_in_one_transaction(&statements, self.info().capabilities);
                let closed = || SchemaError::Session("the session is closed".into());
                let (reply, rx) = oneshot::channel();
                self.send(
                    Command::RunSchema {
                        statements,
                        atomic,
                        reply,
                    },
                    mark,
                )
                .await
                .map_err(|_| closed())?;
                rx.await.map_err(|_| closed())?
            },
        )
        .await
    }

    /// Start loading rows into `spec.target` (Phase 13e). The session is busy until the returned
    /// [`Loader`](crate::Loader) finishes or is dropped, so use a dedicated session. Read-only
    /// sessions are refused before `BEGIN`.
    pub async fn load(
        &self,
        spec: saveslot_core::load::LoadSpec,
    ) -> Result<crate::Loader, CoreError> {
        self.check_runs_statements()?;
        if self.info().read_only {
            return Err(CoreError::Invalid(
                "this connection is read-only, so nothing can be loaded".into(),
            ));
        }
        crate::load::check_spec(&spec)?;
        let (timer, mark) = self.start_timer(saveslot_core::timing::OpKind::Load, None);
        let (tx, rx) = mpsc::channel(1);
        let (ready, ready_rx) = oneshot::channel();
        self.send(Command::Load { spec, rx, ready }, mark)
            .await
            .map_err(|_| CoreError::SessionClosed)?;
        ready_rx.await.map_err(|_| CoreError::SessionClosed)??;
        Ok(crate::Loader { tx, timer })
    }

    /// Transaction status after the last [`execute`](Self::execute).
    pub fn tx_status(&self) -> TxStatus {
        TxStatus::from_u8(self.tx_status.load(Ordering::SeqCst))
    }

    /// Run a parameterised statement; every selected column must be `::text`.
    pub async fn query_params(
        &self,
        sql: &str,
        params: Vec<String>,
    ) -> Result<Arc<ResultSet>, CoreError> {
        self.timed(
            saveslot_core::timing::OpKind::Query,
            Some(sql),
            Result::is_ok,
            move |mark| async move {
                let (reply, rx) = oneshot::channel();
                self.send(
                    Command::Params {
                        sql: sql.to_owned(),
                        params,
                        reply,
                    },
                    mark,
                )
                .await
                .map_err(|_| CoreError::SessionClosed)?;
                rx.await.map_err(|_| CoreError::SessionClosed)?
            },
        )
        .await
    }

    pub async fn sleep(&self, dur: Duration) -> Result<Arc<ResultSet>, CoreError> {
        self.timed(
            saveslot_core::timing::OpKind::Query,
            None,
            Result::is_ok,
            move |mark| async move {
                let (reply, rx) = oneshot::channel();
                self.send(Command::Sleep { dur, reply }, mark)
                    .await
                    .map_err(|_| CoreError::SessionClosed)?;
                rx.await.map_err(|_| CoreError::SessionClosed)?
            },
        )
        .await
    }

    /// Out-of-band cancel over a separate socket; bypasses the command queue.
    /// The future is driven on `rt`, so it can be called (and awaited) from the UI thread.
    pub async fn cancel(&self, rt: &DriverRuntime) -> Result<(), CoreError> {
        let (cancel, gate) = (self.cancel.clone(), self.cancels.close());
        let (tx, rx) = oneshot::channel();
        rt.spawn(async move {
            let res = cancel.fire().await;
            drop(gate);
            let _ = tx.send(res);
        });
        rx.await.unwrap_or(Err(CoreError::SessionClosed))
    }

    /// Cancel and keep cancelling until the running statement ends (or `max` passes).
    ///
    /// A cancel request only reaches a statement that is already executing: one sent while the
    /// driver is between the steps of a statement (prepare, cursor setup) is silently lost, so it is
    /// re-sent every 400 ms. Returns once the session is idle again. Statements sent meanwhile wait,
    /// so the cancel cannot hit them.
    pub async fn cancel_until_idle(
        &self,
        rt: &DriverRuntime,
        max: Duration,
    ) -> Result<(), CoreError> {
        self.start_cancel(rt, max)
            .await
            .unwrap_or(Err(CoreError::SessionClosed))
    }

    /// [`cancel_until_idle`](Self::cancel_until_idle) for callers that go on at once.
    pub fn cancel_in_background(&self, rt: &DriverRuntime, max: Duration) {
        drop(self.start_cancel(rt, max));
    }

    fn start_cancel(
        &self,
        rt: &DriverRuntime,
        max: Duration,
    ) -> oneshot::Receiver<Result<(), CoreError>> {
        let (cancel, mut state) = (self.cancel.clone(), self.state.clone());
        let gate = self.cancels.close();
        let (tx, rx) = oneshot::channel();
        rt.spawn(async move {
            let deadline = Instant::now() + max;
            let res = loop {
                if let Err(e) = cancel.fire().await {
                    break Err(e);
                }
                let busy = |s: &SessionState| *s == SessionState::Busy;
                let _ =
                    tokio::time::timeout(Duration::from_millis(400), state.wait_for(|s| !busy(s)))
                        .await;
                if !busy(&state.borrow()) || Instant::now() >= deadline {
                    break Ok(());
                }
            };
            drop(gate);
            let _ = tx.send(res);
        });
        rx
    }

    /// Ask the actor to stop (best effort, never blocks).
    pub fn close(&self) {
        let _ = self.tx.try_send(Envelope::new(Command::Close, None));
    }
}

/// Set `Busy` or `Idle`, unless the connection is gone: the connection task reports `Broken` once,
/// and a command taken after that must not hide it (watchers only see the latest value).
fn set_live_state(state: &watch::Sender<SessionState>, next: SessionState) {
    state.send_if_modified(|current| {
        let change = *current != SessionState::Broken && *current != next;
        if change {
            *current = next;
        }
        change
    });
}

fn spawn_connection<S, T>(
    mut conn: tokio_postgres::Connection<S, T>,
    state: Arc<watch::Sender<SessionState>>,
    mut on_message: impl FnMut(&tokio_postgres::error::DbError) + Send + 'static,
) -> JoinHandle<()>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        // Drive the connection. A message is handed on before the result of its statement.
        loop {
            match std::future::poll_fn(|cx| conn.poll_message(cx)).await {
                Some(Ok(tokio_postgres::AsyncMessage::Notice(n))) => on_message(&n),
                Some(Ok(_)) => {}
                Some(Err(e)) => {
                    tracing::warn!(error = %e, "connection ended");
                    break;
                }
                None => break,
            }
        }
        let _ = state.send(SessionState::Broken);
    })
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

/// Time zone names are placed in a `SET` statement, so only plain names are accepted.
fn safe_timezone(s: &str) -> &str {
    let ok = !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '/' | '+' | '-' | ':'));
    if ok { s } else { "UTC" }
}

/// Design §6.5. Each `SET` is tolerant (logged and skipped) except read-only enforcement.
async fn init_session(client: &Client, profile: &ConnectionProfile) -> Result<(), CoreError> {
    let read_only = profile.read_only;
    let timezone = profile
        .options
        .get(saveslot_core::OPT_TIMEZONE)
        .map_or("UTC", |s| safe_timezone(s));
    let timeout_ms: u64 = profile
        .options
        .get(saveslot_core::OPT_STATEMENT_TIMEOUT_MS)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let mut sets = vec![
        format!(
            "SET application_name = {}",
            saveslot_core::quote_literal(&profile.session.application_name())
        ),
        "SET DateStyle = 'ISO, YMD'".to_owned(),
        "SET IntervalStyle = 'postgres'".to_owned(),
        "SET extra_float_digits = 3".to_owned(),
        "SET bytea_output = 'hex'".to_owned(),
        format!("SET TimeZone = '{timezone}'"),
    ];
    if timeout_ms > 0 {
        sets.push(format!("SET statement_timeout = {timeout_ms}"));
    }
    // The profile's own options come last, so they win over the global settings above.
    sets.extend(profile.session.set_statements());
    for set in sets.iter().map(String::as_str) {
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
    run_startup_script(client, &profile.session.startup_script).await
}

/// Run the profile's startup script one statement at a time. A failure names the line (of the
/// script) and the server's message, and fails the connection.
async fn run_startup_script(client: &Client, script: &str) -> Result<(), CoreError> {
    for span in saveslot_core::sql::split(script) {
        let text = span.text(script);
        if let Err(e) = client.simple_query(text).await {
            let line = script[..span.byte_range.start].matches('\n').count() + 1;
            let why = match e.as_db_error() {
                Some(d) => format!("{} (SQLSTATE {})", d.message(), d.code().code()),
                None => e.to_string(),
            };
            return Err(CoreError::Connect {
                kind: ConnectErrorKind::Other,
                details: format!("the startup script failed at line {line}: {why}"),
            });
        }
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
    let engine = if version_string.contains("CockroachDB") {
        EngineKind::Cockroach
    } else {
        EngineKind::Postgres
    };
    let server_version = match engine {
        EngineKind::Cockroach => parse_crdb_version(&version_string),
        _ => text_rows(client, "SHOW server_version")
            .await
            .ok()
            .and_then(|r| r.first().and_then(|r| r.first().cloned().flatten()))
            .and_then(|v| v.split_whitespace().next().map(str::to_owned))
            .unwrap_or_else(|| parse_pg_version(&version_string)),
    };
    let capabilities = match engine {
        EngineKind::Cockroach => EngineKind::cockroach_capabilities(&server_version),
        _ => engine.capabilities(),
    };
    Ok(ServerInfo {
        engine,
        capabilities,
        version_string,
        server_version,
        current_user: get(1),
        current_database: get(2),
        tls,
        read_only,
        mysql: None,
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

pub(crate) async fn text_rows(
    client: &Client,
    sql: &str,
) -> Result<Vec<Vec<Option<String>>>, CoreError> {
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

pub(crate) async fn run_params(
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

fn fake_error(code: &str, msg: &str, position: Option<u32>) -> DbError {
    DbError {
        sqlstate: code.into(),
        severity: "ERROR".into(),
        message: msg.into(),
        detail: None,
        hint: None,
        position,
        context: None,
    }
}

/// Convert a query-time error: server errors keep their diagnostics, others are classified.
pub(crate) fn to_core(e: &tokio_postgres::Error) -> CoreError {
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
            context: db.where_().map(str::to_owned),
        });
    }
    connect_error(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Its host and port are defaults that were never meant.
    #[cfg(not(feature = "duckdb"))]
    #[test]
    fn a_duckdb_profile_is_refused_and_not_taken_for_postgresql() {
        let rt = DriverRuntime::new(1).unwrap();
        let settings = saveslot_core::DuckDbSettings::in_memory();
        let p = ConnectionProfile::duckdb("d", settings);
        let refused = rt.handle().block_on(SessionHandle::connect(&rt, &p, None));
        let Err(CoreError::Connect { details, .. }) = refused else {
            panic!("connected, or another error");
        };
        assert_eq!(details, "This build of SaveSlot has no DuckDB support.");
    }

    /// Its host and port are defaults that were never meant.
    #[cfg(feature = "duckdb")]
    #[test]
    fn a_duckdb_profile_opens_duckdb_and_not_postgresql() {
        let rt = DriverRuntime::new(1).unwrap();
        let settings = saveslot_core::DuckDbSettings::in_memory();
        let p = ConnectionProfile::duckdb("d", settings);
        let session = rt
            .handle()
            .block_on(SessionHandle::connect(&rt, &p, None))
            .unwrap();
        assert_eq!(session.info().engine, EngineKind::DuckDb);
        assert!(session.is_embedded());
    }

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
