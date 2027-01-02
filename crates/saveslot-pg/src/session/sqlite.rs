//! SQLite sessions (ADR-018): [`saveslot_sqlite::Engine`] behind the embedded engines' loop, and
//! backup and restore, which only SQLite has.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use saveslot_core::load::LoadSpec;
use saveslot_core::timing::OpKind;
use saveslot_core::{
    ApplyError, ApplyOptions, ApplyOutcome, ConnectionProfile, CoreError, DatabaseInfo, EditPlan,
    ExecOptions, ExecResult, RelationInfo, ResultSet, SchemaError, SchemaInfo, SchemaOutcome,
    SchemaStatement, ServerInfo, StreamEvent, TableColumn, TableDescription,
};
use saveslot_model::{Level, RelationStats, SchemaModel};
use saveslot_sqlite::Engine;
use tokio::sync::{mpsc, oneshot};

use super::embedded::EmbeddedEngine;
use super::{Canceller, Command, SessionHandle};
use crate::load::LoadMsg;

/// Work for the engine's thread that only SQLite can do.
pub(crate) type SqliteJob = Box<dyn FnOnce(&mut Engine) + Send>;

impl SessionHandle {
    /// Open the profile's file on a new thread. The future resolves once the file is open.
    pub(super) async fn connect_sqlite(profile: &ConnectionProfile) -> Result<Self, CoreError> {
        Self::connect_embedded("saveslot-sqlite", profile, |profile| {
            let engine = Engine::open(profile)?;
            let cancel = Canceller::Sqlite(Arc::new(engine.interrupt_handle()));
            Ok((engine, cancel))
        })
        .await
    }

    /// Run `f` on the engine of a SQLite session.
    async fn on_sqlite<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Engine) -> Result<T, CoreError> + Send + 'static,
    ) -> Result<T, CoreError> {
        self.check_runs_statements()?;
        self.timed(
            OpKind::EngineCall,
            None,
            Result::is_ok,
            move |mark| async move {
                let (reply, rx) = oneshot::channel();
                let job: SqliteJob = Box::new(move |engine| {
                    let _ = reply.send(f(engine));
                });
                self.send(Command::Sqlite(job), mark)
                    .await
                    .map_err(|_| CoreError::SessionClosed)?;
                rx.await.map_err(|_| CoreError::SessionClosed)?
            },
        )
        .await
    }
}

/// A running SQLite backup: pages done and in all, and a flag that stops it.
#[derive(Debug, Default)]
pub struct BackupProgress {
    pub done: std::sync::atomic::AtomicU64,
    pub total: std::sync::atomic::AtomicU64,
    pub cancel: std::sync::atomic::AtomicBool,
}

impl SessionHandle {
    /// Write a consistent copy of this SQLite database to the new file `path` (Phase 13g),
    /// reporting pages through `progress`.
    pub async fn sqlite_backup(
        &self,
        path: std::path::PathBuf,
        progress: Arc<BackupProgress>,
    ) -> Result<(), CoreError> {
        self.require_sqlite()?;
        self.on_sqlite(move |e| {
            e.backup_to(&path, |done, all| {
                progress.done.store(done, Ordering::Relaxed);
                progress.total.store(all, Ordering::Relaxed);
                !progress.cancel.load(Ordering::Relaxed)
            })
        })
        .await
    }

    /// Replace this SQLite database's tables with those of the backup at `path`, in one
    /// transaction. Refused on a read-only connection.
    pub async fn sqlite_restore(
        &self,
        path: std::path::PathBuf,
    ) -> Result<saveslot_sqlite::RestoreReport, CoreError> {
        self.require_sqlite()?;
        if self.info().read_only {
            return Err(CoreError::Invalid(
                "this connection is read-only, so nothing can be restored into it".into(),
            ));
        }
        self.on_sqlite(move |e| e.restore_from(&path)).await
    }

    fn require_sqlite(&self) -> Result<(), CoreError> {
        self.check_runs_statements()?;
        if self.info().engine == saveslot_core::EngineKind::Sqlite {
            Ok(())
        } else {
            Err(CoreError::Invalid(
                "only a SQLite connection has a file to back up".into(),
            ))
        }
    }
}

impl EmbeddedEngine for Engine {
    fn info(&self) -> &ServerInfo {
        Engine::info(self)
    }
    fn ping(&self) -> Result<Duration, CoreError> {
        Engine::ping(self)
    }
    fn query_timeout(
        &mut self,
        sql: &str,
        max_rows: usize,
        timeout: Option<Duration>,
    ) -> Result<ResultSet, CoreError> {
        Engine::query_timeout(self, sql, max_rows, timeout)
    }
    fn query_params(&mut self, sql: &str, params: &[String]) -> Result<ResultSet, CoreError> {
        Engine::query_params(self, sql, params)
    }
    fn execute_bound(
        &mut self,
        sql: &str,
        binds: &[Option<String>],
        opts: ExecOptions,
    ) -> ExecResult {
        Engine::execute_bound(self, sql, binds, opts)
    }
    fn apply(&mut self, plan: &EditPlan, opts: ApplyOptions) -> Result<ApplyOutcome, ApplyError> {
        Engine::apply(self, plan, opts)
    }
    fn run_schema(
        &mut self,
        statements: &[SchemaStatement],
        atomic: bool,
    ) -> Result<SchemaOutcome, SchemaError> {
        Engine::run_schema(self, statements, atomic)
    }
    fn stream(
        &mut self,
        sql: &str,
        params: &[String],
        batch_rows: usize,
        emit: &mut dyn FnMut(StreamEvent) -> bool,
    ) {
        Engine::stream(self, sql, params, batch_rows, emit);
    }
    fn serve_load(
        &mut self,
        spec: LoadSpec,
        rx: mpsc::Receiver<LoadMsg>,
        ready: oneshot::Sender<Result<(), CoreError>>,
    ) {
        crate::load::serve_embedded_load(self, spec, rx, ready);
    }
    fn sqlite(&mut self) -> Option<&mut Engine> {
        Some(self)
    }
    fn list_databases(&self) -> Result<Vec<DatabaseInfo>, CoreError> {
        Ok(Engine::list_databases(self))
    }
    fn list_schemas(&self) -> Result<Vec<SchemaInfo>, CoreError> {
        Engine::list_schemas(self)
    }
    fn list_relations(&self, schema: &str) -> Result<Vec<RelationInfo>, CoreError> {
        Engine::list_relations(self, schema)
    }
    /// SQLite keeps no row estimates (`sqlite_stat1` only after ANALYZE, and per index).
    fn estimate_rows(&self, _schema: &str, _table: &str) -> Result<Option<i64>, CoreError> {
        Ok(None)
    }
    fn table_columns(&self, schema: &str, table: &str) -> Result<Vec<TableColumn>, CoreError> {
        Engine::table_columns(self, schema, table)
    }
    fn describe(&self, schema: &str, table: &str) -> Result<TableDescription, CoreError> {
        Engine::describe(self, schema, table)
    }
    fn ddl(&self, schema: &str, table: &str) -> Result<String, CoreError> {
        Engine::ddl(self, schema, table)
    }
    fn schema_fingerprint(&self, schema: &str) -> Result<String, CoreError> {
        Engine::schema_fingerprint(self, schema)
    }
    fn introspect_schema(
        &self,
        schema: &str,
        level: Level,
        now: u64,
    ) -> Result<SchemaModel, CoreError> {
        Engine::introspect_schema(self, schema, level, now)
    }
    fn relation_stats(&self, schema: &str, name: &str) -> Result<RelationStats, CoreError> {
        Engine::relation_stats(self, schema, name)
    }
}
