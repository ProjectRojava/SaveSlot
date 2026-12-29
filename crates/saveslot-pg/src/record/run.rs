//! The run. Everything it does to the server happens in one transaction that ends in `ROLLBACK`
//! or with the connection; there is no `COMMIT` in this file. Text of the user and of routines goes
//! through the extended protocol only, where the server refuses a second statement.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use saveslot_core::recording::{
    Argument, Flow, Limits, RecordedRoutine, Recorder, Recording, RunEnd, ServerMessage,
};
use saveslot_core::sql::{split, unsupported_reason};
use saveslot_core::tx_mode::{StatementClass, classify_statement};
use saveslot_core::{
    Binds, Capabilities, Cell, ConnectionProfile, CoreError, DbError, EngineKind, Secret,
    StatementOutcome,
};
use tokio::sync::{Notify, oneshot, watch};
use tokio::time::Instant;
use tokio_postgres::Client;

use crate::DriverRuntime;
use crate::exec::{placeholder_casts, run_cast, to_db_error};
use crate::session::{Opened, open_alone, run_params, text_rows};

/// Rows of the statement's result that are kept.
const MOST_ROWS: usize = 1_000;
/// A cancel only reaches a statement that is already running, so it is sent again.
const CANCEL_EVERY: Duration = Duration::from_millis(400);
/// A routine can catch a cancel and go on. After this the connection is closed.
const CANCEL_FOR: Duration = Duration::from_secs(10);

/// A routine and the copy of it that reports its steps.
#[derive(Debug, Clone)]
pub struct CopyToRun {
    /// The routine on the server, where it is known.
    pub oid: Option<u32>,
    pub routine: RecordedRoutine,
    pub sql: String,
}

#[derive(Debug, Clone)]
pub struct RecordRequest {
    /// What the reports begin with; not to be found in any routine of the server.
    pub mark: String,
    /// Their steps are numbered through, in this order.
    pub copies: Vec<CopyToRun>,
    /// With `$1`, `$2`, … for the values of `binds`.
    pub statement: String,
    pub binds: Binds,
    pub limits: Limits,
}

/// Why a statement cannot be recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotRun {
    Empty,
    MoreThanOne,
    /// `COMMIT`, `ROLLBACK`, `PREPARE TRANSACTION` and the like.
    EndsTransaction,
    /// It cannot run in a transaction, or not from here.
    NotInTransaction,
}

#[derive(Debug)]
pub enum RecordError {
    Connect(CoreError),
    /// The connection is read-only, or the server is: no copy can be made.
    ReadOnly,
    /// `standard_conforming_strings` is off: strings do not end where SaveSlot reads their end.
    OldStrings,
    Statement(NotRun),
    /// The server refused the copy of a routine. The statement did not run.
    Refused {
        routine: String,
        error: Box<DbError>,
    },
}

pub fn check_statement(sql: &str) -> Result<(), NotRun> {
    match split(sql).len() {
        0 => return Err(NotRun::Empty),
        1 => {}
        _ => return Err(NotRun::MoreThanOne),
    }
    let mut words = split(sql).into_iter().flat_map(|s| {
        s.text(sql)
            .split_whitespace()
            .take(2)
            .map(str::to_uppercase)
            .collect::<Vec<_>>()
    });
    if words.next().as_deref() == Some("PREPARE") && words.next().as_deref() == Some("TRANSACTION")
    {
        return Err(NotRun::EndsTransaction);
    }
    match classify_statement(sql) {
        StatementClass::TxControl => Err(NotRun::EndsTransaction),
        StatementClass::Read | StatementClass::Write | StatementClass::Ddl
            if unsupported_reason(sql).is_none() =>
        {
            Ok(())
        }
        _ => Err(NotRun::NotInTransaction),
    }
}

/// A run in progress. Dropping it cancels it.
pub struct RecordRun {
    steps: Arc<AtomicUsize>,
    stop: watch::Sender<bool>,
    result: oneshot::Receiver<Result<Recording, RecordError>>,
}

impl RecordRun {
    /// The steps recorded so far.
    pub fn steps(&self) -> usize {
        self.steps.load(Ordering::Relaxed)
    }

    /// The run ends soon, with what was recorded until then.
    pub fn cancel(&self) {
        let _ = self.stop.send(true);
    }

    /// Resolves once the run is undone.
    pub async fn finished(&mut self) -> Result<Recording, RecordError> {
        (&mut self.result)
            .await
            .unwrap_or(Err(RecordError::Connect(CoreError::SessionClosed)))
    }
}

/// Start a run on a connection of its own.
pub fn record(
    rt: &DriverRuntime,
    profile: &ConnectionProfile,
    password: Option<Secret>,
    request: RecordRequest,
) -> RecordRun {
    let steps = Arc::new(AtomicUsize::new(0));
    let (stop, stopped) = watch::channel(false);
    let (tx, result) = oneshot::channel();
    let (profile, counter) = (profile.clone(), steps.clone());
    rt.spawn(async move {
        let _ = tx.send(run(profile, password, request, counter, stopped).await);
    });
    RecordRun {
        steps,
        stop,
        result,
    }
}

/// What the connection's messages go to.
struct Shared {
    /// Taken when the run is over.
    recorder: Mutex<Option<Recorder>>,
    /// Set once the copies are made: from then on messages belong to the run.
    running: AtomicBool,
    limit: Notify,
    steps: Arc<AtomicUsize>,
}

impl Shared {
    fn with_recorder<T>(&self, f: impl FnOnce(&mut Recorder) -> T) -> Option<T> {
        let mut recorder = self.recorder.lock().unwrap_or_else(|e| e.into_inner());
        recorder.as_mut().map(f)
    }

    fn message(&self, m: &tokio_postgres::error::DbError) {
        if !self.running.load(Ordering::SeqCst) {
            return;
        }
        let message = ServerMessage {
            severity: m
                .parsed_severity()
                .map_or_else(|| m.severity().to_owned(), |s| s.to_string()),
            message: m.message().to_owned(),
            context: m.where_().map(str::to_owned),
        };
        let flow = self.with_recorder(|r| {
            let flow = r.message(message);
            self.steps.store(r.len(), Ordering::Relaxed);
            flow
        });
        if flow == Some(Flow::Stop) {
            self.limit.notify_one();
        }
    }

    fn finish(&self, end: RunEnd) -> Option<Recording> {
        let mut recorder = self.recorder.lock().unwrap_or_else(|e| e.into_inner());
        recorder.take().map(|r| r.finish(end))
    }
}

/// Why the work ended without an outcome of the statement.
enum Ended {
    Error(RecordError),
    Lost(String),
    /// Seen between two statements.
    Stopped,
}

async fn run(
    profile: ConnectionProfile,
    password: Option<Secret>,
    request: RecordRequest,
    steps: Arc<AtomicUsize>,
    mut stopped: watch::Receiver<bool>,
) -> Result<Recording, RecordError> {
    check_statement(&request.statement).map_err(RecordError::Statement)?;
    if profile.read_only {
        return Err(RecordError::ReadOnly);
    }
    if profile.engine != EngineKind::Postgres || profile.ddl.is_some() {
        return Err(not_here());
    }
    let routines = request.copies.iter().map(|c| c.routine.clone()).collect();
    let recorder = Recorder::new(request.mark.clone(), routines, request.limits);
    let shared = Arc::new(Shared {
        recorder: Mutex::new(Some(recorder)),
        running: AtomicBool::new(false),
        limit: Notify::new(),
        steps,
    });
    let done = |end| shared.finish(end).ok_or_else(not_here);
    let mut stop = std::pin::pin!(async {
        // An error means that the run was dropped, which stops it too.
        let _ = stopped.wait_for(|s| *s).await;
    });

    let listener = shared.clone();
    let opened = tokio::select! {
        r = open_alone(&profile, password, move |m| listener.message(m)) => r,
        () = &mut stop => return done(RunEnd::Cancelled),
    };
    let Opened {
        client,
        cancel,
        info,
        mut connection,
    } = opened.map_err(RecordError::Connect)?;
    if !info
        .capabilities
        .contains(Capabilities::ROUTINES | Capabilities::TRANSACTIONAL_DDL)
    {
        return Err(not_here());
    }

    let stopping = AtomicBool::new(false);
    let ended = {
        let mut work = std::pin::pin!(work(&client, &request, &shared, &stopping));
        let first = tokio::select! {
            r = &mut work => Some(r),
            () = &mut stop => None,
            () = shared.limit.notified() => None,
        };
        match first {
            Some(r) => Some(r),
            None => {
                stopping.store(true, Ordering::SeqCst);
                let until = Instant::now() + CANCEL_FOR;
                loop {
                    tokio::select! {
                        r = &mut work => break Some(r),
                        r = cancel.fire() => if let Err(e) = r {
                            tracing::warn!(error = %e, "a cancel request failed");
                        },
                    }
                    if let Ok(r) = tokio::time::timeout(CANCEL_EVERY, &mut work).await {
                        break Some(r);
                    }
                    if Instant::now() >= until {
                        break None;
                    }
                }
            }
        }
    };
    // A routine can raise an error with the code of a lost connection, or pass on one from another
    // server. If this server still answers, the connection is not lost.
    let mut answers = false;
    if ended.is_some() {
        // If this fails, the end of the connection undoes the run.
        let undo = tokio::time::timeout(CANCEL_FOR, client.batch_execute("ROLLBACK")).await;
        answers = matches!(undo, Ok(Ok(())));
        drop(client);
        let _ = tokio::time::timeout(Duration::from_secs(1), &mut connection).await;
    }
    // Without this the connection stays until the statement ends.
    connection.abort();

    let stopping = stopping.load(Ordering::SeqCst);
    match ended {
        Some(Ok(StatementOutcome::Error(_)) | Err(Ended::Error(_))) if stopping => {
            done(RunEnd::Cancelled)
        }
        None | Some(Err(Ended::Stopped)) => done(RunEnd::Cancelled),
        Some(Ok(StatementOutcome::Error(e))) if !answers && lost(&e) => {
            done(RunEnd::ConnectionLost(e.message))
        }
        Some(Err(Ended::Error(RecordError::Refused { error, .. }))) if !answers && lost(&error) => {
            done(RunEnd::ConnectionLost(error.message))
        }
        Some(Ok(StatementOutcome::Error(e))) => done(RunEnd::Failed(e)),
        Some(Ok(outcome)) => done(RunEnd::Finished(outcome)),
        Some(Err(Ended::Lost(why))) => done(RunEnd::ConnectionLost(why)),
        Some(Err(Ended::Error(e))) => Err(e),
    }
}

fn not_here() -> RecordError {
    RecordError::Connect(CoreError::Invalid(
        "a run can only be recorded on PostgreSQL".into(),
    ))
}

/// Whether an error can be the end of the connection: the server shuts down, or ended the session.
fn lost(e: &DbError) -> bool {
    e.sqlstate.starts_with("08") || matches!(e.sqlstate.as_str(), "57P01" | "57P02" | "57P05")
}

async fn work(
    client: &Client,
    request: &RecordRequest,
    shared: &Shared,
    stopping: &AtomicBool,
) -> Result<StatementOutcome, Ended> {
    let gone = |e: &tokio_postgres::Error| Ended::Lost(e.to_string());
    let go_on = || match stopping.load(Ordering::SeqCst) {
        true => Err(Ended::Stopped),
        false => Ok(()),
    };
    // Lets the server notice that this end is gone while a routine runs. Not every server can.
    let _ = client
        .batch_execute("SET client_connection_check_interval = '1s'")
        .await;
    client.batch_execute("BEGIN").await.map_err(|e| gone(&e))?;
    for (setting, wanted, otherwise) in [
        ("transaction_read_only", "off", RecordError::ReadOnly),
        ("standard_conforming_strings", "on", RecordError::OldStrings),
    ] {
        let rows = text_rows(client, &format!("SHOW {setting}"))
            .await
            .map_err(|e| Ended::Lost(format!("{e:?}")))?;
        if rows
            .first()
            .and_then(|r| r.first())
            .cloned()
            .flatten()
            .as_deref()
            != Some(wanted)
        {
            return Err(Ended::Error(otherwise));
        }
    }
    // The messages of a parallel worker come out of order.
    client
        .batch_execute("SET LOCAL max_parallel_workers_per_gather = 0")
        .await
        .map_err(|e| gone(&e))?;

    let mut seen = Vec::new();
    for (i, copy) in request.copies.iter().enumerate() {
        go_on()?;
        // The editor's text is the first copy. Where that is a routine the server has, and its
        // text calls it, the server's version must not take its place.
        if copy
            .oid
            .is_some_and(|oid| seen.iter().any(|s: &String| *s == oid.to_string()))
        {
            continue;
        }
        if let Err(e) = client.execute(copy.sql.as_str(), &[]).await {
            let error = to_db_error(&e, &copy.sql).ok_or_else(|| gone(&e))?;
            let routine = format!("{}.{}", copy.routine.schema, copy.routine.name);
            return Err(Ended::Error(RecordError::Refused {
                routine,
                error: Box::new(error),
            }));
        }
        if let Some((oid, arguments)) = signature(client, &request.mark, &seen).await? {
            seen.push(oid);
            shared.with_recorder(|r| r.set_signature(i, arguments));
        }
    }

    go_on()?;
    let mut casts = Vec::new();
    if !request.binds.is_empty() {
        client
            .batch_execute("SAVEPOINT saveslot_types")
            .await
            .map_err(|e| gone(&e))?;
        casts = placeholder_casts(client, &request.statement, &request.binds).await;
        client
            .batch_execute("ROLLBACK TO SAVEPOINT saveslot_types")
            .await
            .map_err(|e| gone(&e))?;
    }
    go_on()?;
    shared.running.store(true, Ordering::SeqCst);
    Ok(run_cast(
        client,
        &request.statement,
        &request.binds,
        &casts,
        Some(MOST_ROWS),
        true,
    )
    .await)
}

/// The routine that was just copied, by its mark: its oid and its input arguments.
async fn signature(
    client: &Client,
    mark: &str,
    seen: &[String],
) -> Result<Option<(String, Vec<Argument>)>, Ended> {
    let sql = include_str!("../queries/pg/recorded_signature.sql");
    let rows = run_params(client, sql, &[mark.to_owned()])
        .await
        .map_err(|e| Ended::Lost(format!("{e:?}")))?;
    Ok(rows.rows.iter().find_map(|row| match row.as_slice() {
        [Cell::Text(oid), Cell::Text(arguments)] if !seen.iter().any(|s| s.as_str() == &**oid) => {
            Some((oid.to_string(), super::arguments(arguments)?))
        }
        _ => None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_statement_that_stays_in_the_transaction() {
        use NotRun::{Empty, EndsTransaction, MoreThanOne, NotInTransaction};
        for (sql, expected) in [
            ("SELECT f(1)", Ok(())),
            ("  call p(1); -- done", Ok(())),
            ("insert into t values (1)", Ok(())),
            ("DO $$ BEGIN COMMIT; END $$", Ok(())),
            ("CREATE TABLE t (id int)", Ok(())),
            ("", Err(Empty)),
            ("-- nothing", Err(Empty)),
            ("SELECT f(1); SELECT f(2)", Err(MoreThanOne)),
            ("SELECT f(1); COMMIT", Err(MoreThanOne)),
            ("COMMIT", Err(EndsTransaction)),
            ("/* x */ end", Err(EndsTransaction)),
            ("ROLLBACK TO SAVEPOINT s", Err(EndsTransaction)),
            ("prepare transaction 'x'", Err(EndsTransaction)),
            ("PREPARE q AS SELECT 1", Err(NotInTransaction)),
            ("VACUUM", Err(NotInTransaction)),
            ("SET x = 1", Err(NotInTransaction)),
            ("COPY t FROM STDIN", Err(NotInTransaction)),
        ] {
            assert_eq!(check_statement(sql), expected, "{sql}");
        }
    }
}
