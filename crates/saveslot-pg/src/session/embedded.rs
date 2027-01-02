//! Sessions of the embedded engines, SQLite (ADR-018) and DuckDB (ADR-109): the same
//! [`SessionHandle`] and commands, served by an engine on a dedicated OS thread. Its calls block,
//! so they never run on the driver runtime or the UI thread; the handle's futures still await only
//! `tokio::sync`.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use saveslot_core::load::LoadSpec;
use saveslot_core::timing::OpKind;
use saveslot_core::{
    ApplyError, ApplyOptions, ApplyOutcome, ConnectionProfile, CoreError, DatabaseInfo, EditPlan,
    ExecOptions, ExecResult, RelationInfo, ResultSet, SchemaError, SchemaInfo, SchemaOutcome,
    SchemaStatement, ServerInfo, StreamEvent, TableColumn, TableDescription,
};
use saveslot_model::{Level, RelationStats, SchemaModel};
use tokio::sync::{mpsc, oneshot, watch};

use super::{Canceller, Command, Envelope, SessionHandle, SessionState};
use crate::load::LoadMsg;

/// What a session and the explorer ask of an engine that runs in this process.
pub(crate) trait EmbeddedEngine: 'static {
    fn info(&self) -> &ServerInfo;
    fn ping(&self) -> Result<Duration, CoreError>;
    fn query_timeout(
        &mut self,
        sql: &str,
        max_rows: usize,
        timeout: Option<Duration>,
    ) -> Result<ResultSet, CoreError>;
    fn query_params(&mut self, sql: &str, params: &[String]) -> Result<ResultSet, CoreError>;
    fn execute_bound(
        &mut self,
        sql: &str,
        binds: &[Option<String>],
        opts: ExecOptions,
    ) -> ExecResult;
    #[allow(clippy::result_large_err)]
    fn apply(&mut self, plan: &EditPlan, opts: ApplyOptions) -> Result<ApplyOutcome, ApplyError>;
    fn run_schema(
        &mut self,
        statements: &[SchemaStatement],
        atomic: bool,
    ) -> Result<SchemaOutcome, SchemaError>;
    fn stream(
        &mut self,
        sql: &str,
        params: &[String],
        batch_rows: usize,
        emit: &mut dyn FnMut(StreamEvent) -> bool,
    );
    fn serve_load(
        &mut self,
        spec: LoadSpec,
        rx: mpsc::Receiver<LoadMsg>,
        ready: oneshot::Sender<Result<(), CoreError>>,
    );
    /// The SQLite engine itself, for backup and restore, which only it has.
    fn sqlite(&mut self) -> Option<&mut saveslot_sqlite::Engine> {
        None
    }

    fn list_databases(&self) -> Result<Vec<DatabaseInfo>, CoreError>;
    fn list_schemas(&self) -> Result<Vec<SchemaInfo>, CoreError>;
    fn list_relations(&self, schema: &str) -> Result<Vec<RelationInfo>, CoreError>;
    fn estimate_rows(&self, schema: &str, table: &str) -> Result<Option<i64>, CoreError>;
    fn table_columns(&self, schema: &str, table: &str) -> Result<Vec<TableColumn>, CoreError>;
    fn describe(&self, schema: &str, table: &str) -> Result<TableDescription, CoreError>;
    fn ddl(&self, schema: &str, table: &str) -> Result<String, CoreError>;
    fn schema_fingerprint(&self, schema: &str) -> Result<String, CoreError>;
    fn introspect_schema(
        &self,
        schema: &str,
        level: Level,
        now: u64,
    ) -> Result<SchemaModel, CoreError>;
    fn relation_stats(&self, schema: &str, name: &str) -> Result<RelationStats, CoreError>;
}

/// Work for the engine's thread (introspection and other calls that are not commands).
pub(crate) type EmbeddedJob = Box<dyn FnOnce(&mut dyn EmbeddedEngine) + Send>;

impl SessionHandle {
    /// Open an engine on a new thread called `thread` and serve the session there. The future
    /// resolves once `open` has.
    pub(super) async fn connect_embedded<E: EmbeddedEngine>(
        thread: &str,
        profile: &ConnectionProfile,
        open: impl FnOnce(&ConnectionProfile) -> Result<(E, Canceller), CoreError> + Send + 'static,
    ) -> Result<Self, CoreError> {
        profile.validate()?;
        let profile = profile.clone();
        let (opened_tx, opened_rx) = oneshot::channel();
        let (tx, rx) = mpsc::channel::<Envelope>(16);
        let (state_tx, state_rx) = watch::channel(SessionState::Idle);
        let tx_status = Arc::new(AtomicU8::new(0));
        let thread_tx_status = tx_status.clone();
        std::thread::Builder::new()
            .name(thread.into())
            .spawn(move || {
                let (engine, cancel) = match open(&profile) {
                    Ok(opened) => opened,
                    Err(e) => {
                        let _ = opened_tx.send(Err(e));
                        return;
                    }
                };
                let info = Arc::new(engine.info().clone());
                if opened_tx.send(Ok((info, cancel))).is_err() {
                    // The caller gave up on connecting; close the database.
                    return;
                }
                serve(engine, rx, &state_tx, &thread_tx_status);
            })
            .map_err(|e| CoreError::Invalid(format!("could not start the session thread: {e}")))?;
        let (info, cancel) = opened_rx.await.map_err(|_| CoreError::SessionClosed)??;
        Ok(Self {
            tx,
            cancel,
            state: state_rx,
            info,
            tx_status,
            cancels: Default::default(),
            timing: Default::default(),
            folder: None,
        })
    }

    /// Run `f` on the engine of an embedded session. Other sessions refuse the job (their actor
    /// drops it), which surfaces as `SessionClosed`; callers branch on the engine first.
    pub(crate) async fn on_embedded<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut dyn EmbeddedEngine) -> Result<T, CoreError> + Send + 'static,
    ) -> Result<T, CoreError> {
        self.check_runs_statements()?;
        self.timed(
            OpKind::EngineCall,
            None,
            Result::is_ok,
            move |mark| async move {
                let (reply, rx) = oneshot::channel();
                let job: EmbeddedJob = Box::new(move |engine| {
                    let _ = reply.send(f(engine));
                });
                self.send(Command::Embedded(job), mark)
                    .await
                    .map_err(|_| CoreError::SessionClosed)?;
                rx.await.map_err(|_| CoreError::SessionClosed)?
            },
        )
        .await
    }
}

/// The engine thread's loop: one command at a time, until every handle is gone or `Close`.
fn serve<E: EmbeddedEngine>(
    mut engine: E,
    mut rx: mpsc::Receiver<Envelope>,
    state: &watch::Sender<SessionState>,
    tx_status: &AtomicU8,
) {
    while let Some(envelope) = rx.blocking_recv() {
        let cmd = envelope.open();
        if matches!(cmd, Command::Close) {
            break;
        }
        let _ = state.send(SessionState::Busy);
        match cmd {
            Command::Ping { reply } => {
                let _ = reply.send(engine.ping());
            }
            Command::Query {
                sql,
                max_rows,
                timeout,
                reply,
            } => {
                let res = engine.query_timeout(&sql, max_rows, timeout).map(Arc::new);
                let _ = reply.send(res);
            }
            Command::Params { sql, params, reply } => {
                let _ = reply.send(engine.query_params(&sql, &params).map(Arc::new));
            }
            Command::Exec {
                sql,
                binds,
                opts,
                reply,
            } => {
                let res = engine.execute_bound(&sql, &binds.values, opts);
                tx_status.store(res.tx.to_u8(), Ordering::SeqCst);
                let _ = reply.send(res);
            }
            Command::Apply { plan, opts, reply } => {
                let res = if plan.engine == engine.info().engine {
                    engine.apply(&plan, opts)
                } else {
                    Err(ApplyError::Session(
                        "the plan was made for another engine".into(),
                    ))
                };
                let _ = reply.send(res);
            }
            Command::RunSchema {
                statements,
                atomic,
                reply,
            } => {
                let _ = reply.send(engine.run_schema(&statements, atomic));
            }
            Command::Stream {
                sql,
                params,
                batch_rows,
                out,
                ..
            } => {
                // Cancel interrupts the statement (the engine's `Canceller`); a dropped receiver
                // stops it through `emit`.
                engine.stream(&sql, &params, batch_rows, &mut |ev: StreamEvent| {
                    out.blocking_send(ev).is_ok()
                });
            }
            Command::Sleep { reply, .. } => {
                let _ = reply.send(Err(CoreError::Invalid("not a fake session".into())));
            }
            Command::Load { spec, rx, ready } => engine.serve_load(spec, rx, ready),
            Command::Embedded(job) => job(&mut engine),
            // Dropping the job drops its reply: the caller sees `SessionClosed`.
            Command::Sqlite(job) => {
                if let Some(sqlite) = engine.sqlite() {
                    job(sqlite);
                }
            }
            Command::MySql(_) => {}
            Command::Close => {}
        }
        let _ = state.send(SessionState::Idle);
    }
    // `engine` drops here and closes the database.
}
