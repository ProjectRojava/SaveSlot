//! Loading rows (Phase 13e, ADR-049 §4–5). The session actor runs the whole load: it opens the
//! transaction, then takes batches from a channel until the caller finishes (commit) or goes
//! away (rollback). The path is chosen by capability: `COPY FROM STDIN` where the server takes it
//! through the extended protocol, multi-row `INSERT` otherwise.
//!
//! Each batch runs under a savepoint. When the server refuses a batch it is rolled back to the
//! savepoint and tried again row by row, each row under its own savepoint, so the bad rows are
//! named (with their SQLSTATE) and the good ones still load.

use std::collections::HashMap;
use std::io::Cursor;

use futures_util::SinkExt;
use saveslot_core::load::{
    BatchReport, LoadPath, LoadSpec, LoadTarget, RowFailure, copy_csv, copy_sql, insert_sql,
    load_path, triggers_sql, truncate_sql,
};
use saveslot_core::{Capabilities, Cell, CoreError, DbError, Dialect};
use tokio::sync::{mpsc, oneshot};
use tokio_postgres::types::ToSql;
use tokio_postgres::{Client, Statement};

use crate::session::to_core;

/// A message from the [`Loader`](crate::Loader) to the actor.
pub(crate) enum LoadMsg {
    Batch {
        rows: Vec<Vec<Cell>>,
        stop_at_first: bool,
        reply: oneshot::Sender<Result<BatchReport, CoreError>>,
    },
    Finish {
        reply: oneshot::Sender<Result<u64, CoreError>>,
    },
}

/// The caller's end of a running load. Dropping it without [`finish`](Self::finish) rolls the
/// load back (everything since the last commit).
pub struct Loader {
    pub(crate) tx: mpsc::Sender<LoadMsg>,
    /// Reports the load on `finish`, or as failed when dropped first (ADR-079).
    pub(crate) timer: Option<crate::timing::Timer>,
}

impl Loader {
    /// Load one batch. `Err` means the load cannot go on (lost connection, a failed commit); it
    /// has been rolled back.
    pub async fn batch(
        &mut self,
        rows: Vec<Vec<Cell>>,
        stop_at_first: bool,
    ) -> Result<BatchReport, CoreError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(LoadMsg::Batch {
                rows,
                stop_at_first,
                reply,
            })
            .await
            .map_err(|_| CoreError::SessionClosed)?;
        rx.await.map_err(|_| CoreError::SessionClosed)?
    }

    /// Commit; returns the rows loaded in all.
    pub async fn finish(mut self) -> Result<u64, CoreError> {
        let timer = self.timer.take();
        let res = async {
            let (reply, rx) = oneshot::channel();
            self.tx
                .send(LoadMsg::Finish { reply })
                .await
                .map_err(|_| CoreError::SessionClosed)?;
            rx.await.map_err(|_| CoreError::SessionClosed)?
        }
        .await;
        if let Some(t) = timer {
            t.finish(res.is_ok());
        }
        res
    }
}

/// The checks every engine makes before `BEGIN`.
pub(crate) fn check_spec(spec: &LoadSpec) -> Result<(), CoreError> {
    if spec.target.columns.is_empty() {
        return Err(CoreError::Invalid("no columns to load".into()));
    }
    if spec.disable_triggers && spec.commit_every.is_some() {
        // A partial commit would leave the triggers off if the load then failed.
        return Err(CoreError::Invalid(
            "triggers can only be turned off for a load in one transaction".into(),
        ));
    }
    Ok(())
}

pub(crate) async fn run_load(
    client: &Client,
    caps: Capabilities,
    dialect: &'static dyn Dialect,
    spec: LoadSpec,
    mut rx: mpsc::Receiver<LoadMsg>,
    ready: oneshot::Sender<Result<(), CoreError>>,
) {
    let started = start(client, dialect, &spec).await;
    let ok = started.is_ok();
    let _ = ready.send(started);
    if !ok {
        let _ = client.batch_execute("ROLLBACK").await;
        return;
    }
    let mut l = Load {
        client,
        path: load_path(caps, spec.target.columns.len()),
        dialect,
        target: &spec.target,
        statements: HashMap::new(),
        copy_statement: None,
    };
    let (mut total, mut since_commit) = (0u64, 0u64);
    while let Some(msg) = rx.recv().await {
        match msg {
            LoadMsg::Batch {
                rows,
                stop_at_first,
                reply,
            } => match l.batch(&rows, stop_at_first).await {
                Ok(report) => {
                    total += report.loaded;
                    since_commit += report.loaded;
                    if let Some(n) = spec.commit_every
                        && since_commit >= n
                    {
                        since_commit = 0;
                        if let Err(e) = client.batch_execute("COMMIT; BEGIN").await {
                            let _ = reply.send(Err(to_core(&e)));
                            break;
                        }
                    }
                    let _ = reply.send(Ok(report));
                }
                Err(e) => {
                    let _ = reply.send(Err(e));
                    break;
                }
            },
            LoadMsg::Finish { reply } => {
                let _ = reply.send(finish(client, &spec).await.map(|()| total));
                return;
            }
        }
    }
    // The caller went away or the load failed: undo what was not committed.
    let _ = client.batch_execute("ROLLBACK").await;
}

async fn start(client: &Client, d: &dyn Dialect, spec: &LoadSpec) -> Result<(), CoreError> {
    check_spec(spec)?;
    if d.engine() == saveslot_core::EngineKind::Cockroach && !spec.setup_sql.is_empty() {
        // CockroachDB (25.1+) commits an open transaction before DDL by default, so a failed
        // load would keep its CREATE TABLE and a Replace its DROP TABLE. Load sessions are
        // dedicated, so the session-wide setting is safe; it is set before BEGIN because older
        // versions refuse it, and a refusal inside the transaction would abort it.
        let _ = client
            .batch_execute("SET autocommit_before_ddl = false")
            .await;
    }
    let mut sql = vec!["BEGIN".to_owned()];
    sql.extend(spec.setup_sql.iter().cloned());
    if spec.truncate {
        sql.push(truncate_sql(d, &spec.target)?);
    }
    if spec.disable_triggers {
        sql.push(triggers_sql(&spec.target, false)?);
    }
    for s in sql {
        client.batch_execute(&s).await.map_err(|e| to_core(&e))?;
    }
    Ok(())
}

async fn finish(client: &Client, spec: &LoadSpec) -> Result<(), CoreError> {
    let r = async {
        if spec.disable_triggers {
            client
                .batch_execute(&triggers_sql(&spec.target, true)?)
                .await
                .map_err(|e| to_core(&e))?;
        }
        for s in &spec.finish_sql {
            client.batch_execute(s).await.map_err(|e| to_core(&e))?;
        }
        client
            .batch_execute("COMMIT")
            .await
            .map_err(|e| to_core(&e))
    }
    .await;
    if r.is_err() {
        let _ = client.batch_execute("ROLLBACK").await;
    }
    r
}

struct Load<'a> {
    client: &'a Client,
    path: LoadPath,
    dialect: &'static dyn Dialect,
    target: &'a LoadTarget,
    /// Prepared `INSERT`s by row count.
    statements: HashMap<usize, Statement>,
    /// Prepared once: a server far away answers thousands of batches.
    copy_statement: Option<Statement>,
}

impl Load<'_> {
    async fn batch(
        &mut self,
        rows: &[Vec<Cell>],
        stop_at_first: bool,
    ) -> Result<BatchReport, CoreError> {
        if let Some((i, r)) = rows
            .iter()
            .enumerate()
            .find(|(_, r)| r.len() != self.target.columns.len())
        {
            return Err(CoreError::Invalid(format!(
                "row {} has {} values for {} columns",
                i + 1,
                r.len(),
                self.target.columns.len()
            )));
        }
        if rows.is_empty() {
            return Ok(BatchReport::default());
        }
        self.exec("SAVEPOINT saveslot_batch").await?;
        match self.load_rows(rows).await {
            Ok(()) => {
                self.exec("RELEASE SAVEPOINT saveslot_batch").await?;
                return Ok(BatchReport {
                    loaded: rows.len() as u64,
                    failed: Vec::new(),
                });
            }
            Err(e) if e.as_db().is_none() => return Err(e),
            Err(_) => self.exec("ROLLBACK TO SAVEPOINT saveslot_batch").await?,
        }
        // Find the bad rows one by one; the good ones load.
        let mut report = BatchReport::default();
        for (index, row) in rows.iter().enumerate() {
            self.exec("SAVEPOINT saveslot_row").await?;
            match self.insert(std::slice::from_ref(row)).await {
                Ok(()) => {
                    self.exec("RELEASE SAVEPOINT saveslot_row").await?;
                    report.loaded += 1;
                }
                Err(e) => {
                    let Some(error) = e.as_db().cloned() else {
                        return Err(e);
                    };
                    self.exec("ROLLBACK TO SAVEPOINT saveslot_row").await?;
                    report.failed.push(RowFailure { index, error });
                    if stop_at_first {
                        break;
                    }
                }
            }
        }
        self.exec("RELEASE SAVEPOINT saveslot_batch").await?;
        Ok(report)
    }

    async fn exec(&self, sql: &str) -> Result<(), CoreError> {
        self.client
            .batch_execute(sql)
            .await
            .map_err(|e| to_core(&e))
    }

    async fn load_rows(&mut self, rows: &[Vec<Cell>]) -> Result<(), CoreError> {
        match self.path {
            LoadPath::Copy => self.copy(rows).await,
            LoadPath::MultiRowInsert { rows_per_statement } => {
                for chunk in rows.chunks(rows_per_statement) {
                    self.insert(chunk).await?;
                }
                Ok(())
            }
            // Other engines' paths; a PostgreSQL wire session has neither, so it inserts row by
            // row.
            LoadPath::PreparedInsert | LoadPath::LocalInfile => {
                for row in rows {
                    self.insert(std::slice::from_ref(row)).await?;
                }
                Ok(())
            }
        }
    }

    async fn copy(&mut self, rows: &[Vec<Cell>]) -> Result<(), CoreError> {
        let mut buf = Vec::new();
        copy_csv(rows, &mut buf);
        let statement = match &self.copy_statement {
            Some(s) => s.clone(),
            None => {
                let sql = copy_sql(self.target)?;
                let s = self.client.prepare(&sql).await.map_err(|e| to_core(&e))?;
                self.copy_statement.insert(s).clone()
            }
        };
        let sink = self
            .client
            .copy_in::<_, Cursor<Vec<u8>>>(&statement)
            .await
            .map_err(|e| to_core(&e))?;
        let mut sink = std::pin::pin!(sink);
        sink.send(Cursor::new(buf)).await.map_err(|e| to_core(&e))?;
        sink.as_mut().finish().await.map_err(|e| to_core(&e))?;
        Ok(())
    }

    async fn insert(&mut self, rows: &[Vec<Cell>]) -> Result<(), CoreError> {
        let stmt = match self.statements.get(&rows.len()) {
            Some(s) => s.clone(),
            None => {
                let sql = insert_sql(self.dialect, self.target, rows.len())?;
                let s = self.client.prepare(&sql).await.map_err(|e| to_core(&e))?;
                self.statements.insert(rows.len(), s.clone());
                s
            }
        };
        let values: Vec<Option<&str>> = rows.iter().flatten().map(Cell::as_str).collect();
        let params: Vec<&(dyn ToSql + Sync)> =
            values.iter().map(|v| v as &(dyn ToSql + Sync)).collect();
        self.client
            .execute(&stmt, &params)
            .await
            .map_err(|e| to_core(&e))?;
        Ok(())
    }
}

trait AsDb {
    fn as_db(&self) -> Option<&DbError>;
}

impl AsDb for CoreError {
    fn as_db(&self) -> Option<&DbError> {
        match self {
            CoreError::Db(e) => Some(e),
            _ => None,
        }
    }
}

/// What a load needs from an embedded engine.
pub(crate) trait EmbeddedLoad {
    fn load_begin(&mut self, spec: &LoadSpec) -> Result<(), CoreError>;
    fn load_rows(
        &mut self,
        target: &LoadTarget,
        rows: &[Vec<Cell>],
        stop_at_first: bool,
    ) -> Result<BatchReport, CoreError>;
    fn load_commit_and_continue(&mut self) -> Result<(), CoreError>;
    fn load_finish(&mut self, finish_sql: &[String]) -> Result<(), CoreError>;
    fn load_abort(&mut self);
}

/// Each embedded engine has these as its own methods.
macro_rules! embedded_load {
    ($engine:ty) => {
        impl EmbeddedLoad for $engine {
            fn load_begin(&mut self, spec: &LoadSpec) -> Result<(), CoreError> {
                <$engine>::load_begin(self, spec)
            }
            fn load_rows(
                &mut self,
                target: &LoadTarget,
                rows: &[Vec<Cell>],
                stop_at_first: bool,
            ) -> Result<BatchReport, CoreError> {
                <$engine>::load_rows(self, target, rows, stop_at_first)
            }
            fn load_commit_and_continue(&mut self) -> Result<(), CoreError> {
                <$engine>::load_commit_and_continue(self)
            }
            fn load_finish(&mut self, finish_sql: &[String]) -> Result<(), CoreError> {
                <$engine>::load_finish(self, finish_sql)
            }
            fn load_abort(&mut self) {
                <$engine>::load_abort(self)
            }
        }
    };
}
embedded_load!(saveslot_sqlite::Engine);
#[cfg(feature = "duckdb")]
embedded_load!(saveslot_duckdb::Engine);

/// An embedded engine thread's side of a load: the same messages, served with blocking receives.
pub(crate) fn serve_embedded_load(
    engine: &mut impl EmbeddedLoad,
    spec: LoadSpec,
    mut rx: mpsc::Receiver<LoadMsg>,
    ready: oneshot::Sender<Result<(), CoreError>>,
) {
    let started = check_spec(&spec).and_then(|()| engine.load_begin(&spec));
    let ok = started.is_ok();
    let _ = ready.send(started);
    if !ok {
        return;
    }
    let (mut total, mut since_commit) = (0u64, 0u64);
    while let Some(msg) = rx.blocking_recv() {
        match msg {
            LoadMsg::Batch {
                rows,
                stop_at_first,
                reply,
            } => match engine.load_rows(&spec.target, &rows, stop_at_first) {
                Ok(report) => {
                    total += report.loaded;
                    since_commit += report.loaded;
                    if let Some(n) = spec.commit_every
                        && since_commit >= n
                    {
                        since_commit = 0;
                        if let Err(e) = engine.load_commit_and_continue() {
                            let _ = reply.send(Err(e));
                            break;
                        }
                    }
                    let _ = reply.send(Ok(report));
                }
                Err(e) => {
                    let _ = reply.send(Err(e));
                    break;
                }
            },
            LoadMsg::Finish { reply } => {
                let _ = reply.send(engine.load_finish(&spec.finish_sql).map(|()| total));
                return;
            }
        }
    }
    engine.load_abort();
}
