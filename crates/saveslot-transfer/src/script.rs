//! Running a SQL file of any size on a session (Phase 13h, RUN-7, ADR-052).
//!
//! A thread reads the file in 1 MB chunks through [`ScriptSplitter`] and passes statements over a
//! bounded queue, so memory holds a chunk and a few statements however large the file is. The
//! statements run one by one on the session the caller dedicates to the script.
//!
//! Policies:
//! - **Stop** at the first failing statement, or **continue** and log it.
//! - **Single transaction:** `BEGIN` first; at the end, `COMMIT`, or `ROLLBACK` when the script
//!   stopped on an error or was cancelled. Continuing inside one transaction puts each statement
//!   behind a savepoint, because a failed statement aborts the whole transaction on PostgreSQL.
//!
//! Where there are no savepoints (DuckDB), that combination is refused before anything runs.
//!
//! MySQL and MariaDB commit by themselves at DDL, so a script with such a statement is refused as
//! a single transaction before anything runs; `DELIMITER` lines are read by the splitter.
//!
//! psql meta-commands are skipped and logged. `COPY … FROM stdin` carries its rows inline, which
//! only psql can send, so it fails with a pointer to Restore.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use futures_channel::mpsc;
use futures_util::{SinkExt as _, StreamExt as _};
use saveslot_core::guard::commits_implicitly;
use saveslot_core::script::{ScriptSplitter, ScriptStatement};
use saveslot_core::{Capabilities, ExecOptions, StatementOutcome, TxStatus};
use saveslot_pg::SessionHandle;

use crate::TransferError;

/// Bytes read from the file at a time.
const CHUNK: usize = 1024 * 1024;
/// Statements queued between the reader and the session.
const QUEUE: usize = 64;
/// Characters of a statement quoted in the log.
const QUOTED: usize = 120;
/// Failures kept in the summary (all are logged).
const KEPT_FAILURES: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScriptOptions {
    pub stop_on_error: bool,
    pub single_transaction: bool,
}

/// Progress, cancel and the live log, shared with the caller.
#[derive(Clone, Default)]
pub struct ScriptControl {
    pub cancel: Arc<AtomicBool>,
    /// File bytes done.
    pub bytes: Arc<AtomicU64>,
    /// Statements run (including failed ones).
    pub statements: Arc<AtomicU64>,
    /// Log lines not yet taken by the caller ([`ScriptControl::take_log`]).
    log: Arc<Mutex<Vec<String>>>,
}

impl ScriptControl {
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    pub fn take_log(&self) -> Vec<String> {
        self.log
            .lock()
            .map(|mut l| std::mem::take(&mut *l))
            .unwrap_or_default()
    }

    fn log(&self, line: String) {
        if let Ok(mut l) = self.log.lock() {
            l.push(line);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptFailure {
    /// 1-based number of the statement in the file.
    pub statement: u64,
    pub line: u64,
    /// The server's message with its SQLSTATE.
    pub message: String,
    /// The statement's start, for the log.
    pub excerpt: String,
}

impl std::fmt::Display for ScriptFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "statement {} (line {}): {} [{}]",
            self.statement, self.line, self.message, self.excerpt
        )
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScriptSummary {
    /// Statements that ran without error.
    pub succeeded: u64,
    pub failed: u64,
    /// psql meta-commands skipped.
    pub skipped: u64,
    /// The first failures (at most 100; the log has all).
    pub failures: Vec<ScriptFailure>,
    /// Stopped at this failure (stop policy); nothing after it ran.
    pub stopped_at: Option<ScriptFailure>,
    /// A single transaction was rolled back (it stopped on an error).
    pub rolled_back: bool,
}

pub async fn run_script(
    session: &SessionHandle,
    path: &Path,
    opts: ScriptOptions,
    control: &ScriptControl,
) -> Result<ScriptSummary, TransferError> {
    session
        .check_runs_statements()
        .map_err(TransferError::Source)?;
    if session.info().read_only {
        return Err(TransferError::Source(saveslot_core::CoreError::Invalid(
            "this connection is read-only, so a script cannot run on it".into(),
        )));
    }
    // Continuing past an error inside one transaction undoes the failed statement with a
    // savepoint (DuckDB has none, ADR-109).
    if opts.single_transaction
        && !opts.stop_on_error
        && !session
            .info()
            .capabilities
            .contains(Capabilities::SAVEPOINTS)
    {
        return Err(TransferError::Source(saveslot_core::CoreError::Invalid(
            "this database has no savepoints, so a script that continues after an error cannot \
             run as one transaction. Nothing ran; stop at the first error, or run it without a \
             single transaction."
                .into(),
        )));
    }
    let dialect = session.info().sql_dialect();
    // Where DDL commits by itself, the whole file is read for it before anything runs.
    if opts.single_transaction
        && session
            .info()
            .capabilities
            .contains(Capabilities::IMPLICIT_COMMIT_DDL)
    {
        let (path, cancel) = (path.to_path_buf(), control.cancel.clone());
        let (done, checked) = futures_channel::oneshot::channel();
        std::thread::Builder::new()
            .name("saveslot-script-check".into())
            .spawn(move || {
                let _ = done.send(refuse_implicit_commits(&path, dialect, &cancel));
            })
            .map_err(TransferError::Read)?;
        checked.await.map_err(|_| TransferError::Cancelled)??;
    }
    let (tx, mut rx) = mpsc::channel::<Result<ScriptStatement, TransferError>>(QUEUE);
    let reader = {
        let (path, cancel) = (path.to_path_buf(), control.cancel.clone());
        std::thread::Builder::new()
            .name("saveslot-script-reader".into())
            .spawn(move || read_file(path, dialect, cancel, tx))
            .map_err(TransferError::Read)?
    };
    let result = run(session, &mut rx, opts, control).await;
    // Stop the reader first: dropping the receiver ends its sends.
    drop(rx);
    let _ = reader.join();
    result
}

async fn run(
    session: &SessionHandle,
    rx: &mut mpsc::Receiver<Result<ScriptStatement, TransferError>>,
    opts: ScriptOptions,
    control: &ScriptControl,
) -> Result<ScriptSummary, TransferError> {
    let mut summary = ScriptSummary::default();
    let savepoints = opts.single_transaction && !opts.stop_on_error;
    if opts.single_transaction {
        if session.info().engine == saveslot_core::EngineKind::Cockroach {
            // CockroachDB commits an open transaction before DDL by default (25.1+), which
            // would silently split "one transaction" at the first CREATE. The session is the
            // script's own; versions without the setting refuse it, which is fine.
            let _ = simple(session, "SET autocommit_before_ddl = false").await;
        }
        simple(session, "BEGIN").await?;
    }
    let mut number = 0u64;
    let outcome: Result<(), TransferError> = async {
        while let Some(stmt) = rx.next().await {
            if control.cancelled() {
                return Err(TransferError::Cancelled);
            }
            let stmt = stmt?;
            number += 1;
            control.bytes.store(stmt.end_byte, Ordering::Relaxed);
            if stmt.is_meta {
                summary.skipped += 1;
                control.log(format!(
                    "line {}: skipped the psql command {}",
                    stmt.line,
                    excerpt(&stmt.text)
                ));
                continue;
            }
            let failure = |message: String| ScriptFailure {
                statement: number,
                line: stmt.line,
                message,
                excerpt: excerpt(&stmt.text),
            };
            let error = if is_copy_from_stdin(&stmt) {
                Some(failure(
                    "COPY … FROM stdin carries its rows in the file, which only psql can send: \
                     restore this file with Restore… (psql) instead"
                        .into(),
                ))
            } else {
                if savepoints {
                    simple(session, "SAVEPOINT saveslot_script").await?;
                }
                let res = session
                    .execute(
                        &stmt.text,
                        ExecOptions {
                            max_rows: Some(0),
                            statement_timeout: None,
                        },
                    )
                    .await
                    .map_err(TransferError::Source)?;
                if control.cancelled() {
                    return Err(TransferError::Cancelled);
                }
                match res.outcome {
                    StatementOutcome::Error(e) => {
                        if savepoints {
                            simple(session, "ROLLBACK TO SAVEPOINT saveslot_script").await?;
                        }
                        Some(failure(format!("{} (SQLSTATE {})", e.message, e.sqlstate)))
                    }
                    _ => {
                        if savepoints {
                            simple(session, "RELEASE SAVEPOINT saveslot_script").await?;
                        }
                        None
                    }
                }
            };
            control.statements.fetch_add(1, Ordering::Relaxed);
            match error {
                None => summary.succeeded += 1,
                Some(f) => {
                    summary.failed += 1;
                    control.log(f.to_string());
                    if opts.stop_on_error {
                        summary.stopped_at = Some(f);
                        return Ok(());
                    }
                    if summary.failures.len() < KEPT_FAILURES {
                        summary.failures.push(f);
                    }
                }
            }
        }
        Ok(())
    }
    .await;
    match outcome {
        Err(e) => {
            // Cancelled, unreadable or the connection failed: undo what can be undone.
            if opts.single_transaction || session.tx_status() != TxStatus::Idle {
                let _ = simple(session, "ROLLBACK").await;
            }
            Err(e)
        }
        Ok(()) if opts.single_transaction => {
            if summary.stopped_at.is_some() {
                simple(session, "ROLLBACK").await?;
                summary.rolled_back = true;
                control.log("Rolled back: nothing of the script was kept.".into());
            } else {
                // A lost connection here is an ambiguous commit: reported, never retried.
                simple(session, "COMMIT").await.map_err(|e| {
                    TransferError::Source(saveslot_core::CoreError::Invalid(format!(
                        "the commit's outcome is unknown ({e}); check the database before \
                         running the script again"
                    )))
                })?;
            }
            Ok(summary)
        }
        Ok(()) => {
            if session.tx_status() != TxStatus::Idle {
                let _ = simple(session, "ROLLBACK").await;
                control.log("The script left a transaction open; it was rolled back.".into());
            }
            Ok(summary)
        }
    }
}

/// A control statement; an error from it ends the script.
async fn simple(session: &SessionHandle, sql: &str) -> Result<(), TransferError> {
    let res = session
        .execute(
            sql,
            ExecOptions {
                max_rows: Some(0),
                statement_timeout: None,
            },
        )
        .await
        .map_err(TransferError::Source)?;
    match res.outcome {
        StatementOutcome::Error(e) => {
            Err(TransferError::Source(saveslot_core::CoreError::Invalid(
                format!("{sql} failed: {} (SQLSTATE {})", e.message, e.sqlstate),
            )))
        }
        _ => Ok(()),
    }
}

fn is_copy_from_stdin(s: &ScriptStatement) -> bool {
    s.first_keyword == "COPY" && {
        let upper = s.text.to_ascii_uppercase();
        let words: Vec<&str> = upper.split_whitespace().collect();
        words.windows(2).any(|w| w == ["FROM", "STDIN"])
    }
}

fn excerpt(text: &str) -> String {
    let one_line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = one_line.chars().take(QUOTED).collect();
    if one_line.chars().count() > QUOTED {
        out.push('…');
    }
    out
}

/// Read the file through the splitter, giving each statement to `each` until it says to stop or
/// the run is cancelled.
fn each_statement(
    path: &Path,
    dialect: saveslot_core::script::SqlDialect,
    cancel: &AtomicBool,
    mut each: impl FnMut(ScriptStatement) -> bool,
) -> Result<(), TransferError> {
    let mut file = std::fs::File::open(path).map_err(TransferError::Read)?;
    let mut splitter = ScriptSplitter::new(dialect);
    let mut buf = vec![0u8; CHUNK];
    let not_utf8 = |e: saveslot_core::script::ScriptError| {
        TransferError::Read(std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    };
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Ok(());
        }
        let n = match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(TransferError::Read(e)),
        };
        for s in splitter.push(&buf[..n]).map_err(not_utf8)? {
            if !each(s) {
                return Ok(());
            }
        }
    }
    for s in splitter.finish().map_err(not_utf8)? {
        if !each(s) {
            break;
        }
    }
    Ok(())
}

/// Refuse a script with a statement that commits by itself: it could not be one transaction.
fn refuse_implicit_commits(
    path: &Path,
    dialect: saveslot_core::script::SqlDialect,
    cancel: &AtomicBool,
) -> Result<(), TransferError> {
    let mut number = 0u64;
    let mut found = None;
    each_statement(path, dialect, cancel, |s| {
        number += 1;
        if !s.is_meta && commits_implicitly(&s.text) {
            found = Some(format!(
                "statement {number} (line {}) commits by itself on this server, so the script \
                 cannot run as one transaction: {}. Nothing ran; run it without a single \
                 transaction.",
                s.line,
                excerpt(&s.text)
            ));
        }
        found.is_none()
    })?;
    match found {
        Some(m) => Err(TransferError::Source(saveslot_core::CoreError::Invalid(m))),
        None => Ok(()),
    }
}

fn read_file(
    path: PathBuf,
    dialect: saveslot_core::script::SqlDialect,
    cancel: Arc<AtomicBool>,
    mut tx: mpsc::Sender<Result<ScriptStatement, TransferError>>,
) {
    let send = |tx: &mut mpsc::Sender<_>, item| crate::import::block_on(tx.send(item));
    let read = each_statement(&path, dialect, &cancel, |s| send(&mut tx, Ok(s)).is_ok());
    if let Err(e) = read {
        let _ = send(&mut tx, Err(e));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_from_stdin_is_recognised() {
        let s = |text: &str| ScriptStatement {
            text: text.into(),
            line: 1,
            first_keyword: text
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_uppercase(),
            is_meta: false,
            end_byte: 0,
        };
        assert!(is_copy_from_stdin(&s("COPY public.t (a, b) FROM stdin")));
        assert!(!is_copy_from_stdin(&s("COPY t FROM '/tmp/x.csv'")));
        assert!(!is_copy_from_stdin(&s(
            "COPY (SELECT 'from stdin') TO STDOUT"
        )));
    }

    #[test]
    fn excerpts_are_one_short_line() {
        assert_eq!(excerpt("SELECT\n  1,\n  2"), "SELECT 1, 2");
        let long = "x".repeat(200);
        assert_eq!(excerpt(&long).chars().count(), QUOTED + 1);
    }
}
