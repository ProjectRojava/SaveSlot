//! Applying an [`EditPlan`] on MySQL and MariaDB: one transaction, a row-count check per
//! statement, retry of a deadlock or lock-wait timeout, and never a retry after a failure around
//! `COMMIT` (design §10.3; the PostgreSQL twin is `saveslot-pg`'s `apply`).
//!
//! The row count is what the server reports as matched (`CLIENT_FOUND_ROWS`), so an `UPDATE` that
//! sets a column to the value it already holds still counts. MySQL has no `RETURNING`, so an
//! insert's row is read back inside the transaction ([`FetchAfter`]); MariaDB returns it.

use saveslot_core::{
    ApplyError, ApplyOptions, ApplyOutcome, ChangeRef, Chaos, CoreError, EditPlan, FetchAfter,
    PlannedStatement, StatementKind, retry_backoff,
};

use crate::connect::Connection;
use crate::error::MySqlError;
use crate::exec::Outcome;

/// A deadlock (the server already rolled the transaction back) …
const ER_LOCK_DEADLOCK: u16 = 1213;
/// … and a lock wait that ran out (only the statement was rolled back).
const ER_LOCK_WAIT_TIMEOUT: u16 = 1205;
/// The server ended the session (`KILL`, shutdown): whether `COMMIT` got through is unknown.
const ER_CONNECTION_KILLED: u16 = 1927;
const ER_SERVER_SHUTDOWN: u16 = 1053;
const ER_SESSION_WAS_KILLED: u16 = 3169;

enum Attempt {
    Done(ApplyOutcome),
    Retry,
    Fail(ApplyError),
}

/// Runs `plan` in one transaction and returns what the inserts read back. Refusing a read-only
/// session is the caller's job and happens before this is reached.
#[allow(clippy::result_large_err)]
pub async fn apply_plan(
    conn: &mut Connection,
    plan: &EditPlan,
    opts: ApplyOptions,
) -> Result<ApplyOutcome, ApplyError> {
    let max = opts.max_attempts.max(1);
    for attempt in 1..=max {
        match run_once(conn, plan, opts, attempt).await {
            Attempt::Done(mut outcome) => {
                outcome.attempts = attempt;
                return Ok(outcome);
            }
            Attempt::Fail(e) => return Err(e),
            Attempt::Retry if attempt == max => {
                return Err(ApplyError::RetriesExhausted { attempts: attempt });
            }
            Attempt::Retry => tokio::time::sleep(retry_backoff(attempt)).await,
        }
    }
    Err(ApplyError::RetriesExhausted { attempts: max })
}

fn is_retryable(e: &MySqlError) -> bool {
    matches!(e.code(), Some(ER_LOCK_DEADLOCK | ER_LOCK_WAIT_TIMEOUT))
}

/// The session went away, or the server says it ended it: a `COMMIT` that fails like this may or
/// may not have been applied.
fn is_connection_loss(e: &MySqlError) -> bool {
    matches!(e, MySqlError::Lost(_) | MySqlError::Cancelled)
        || matches!(
            e.code(),
            Some(ER_CONNECTION_KILLED | ER_SERVER_SHUTDOWN | ER_SESSION_WAS_KILLED)
        )
}

async fn rollback(conn: &mut Connection) {
    let _ = conn.run("ROLLBACK", &[], None).await;
}

/// The error of a statement, with the change it belongs to.
fn failure(e: MySqlError, st: &PlannedStatement) -> ApplyError {
    let lost = matches!(e, MySqlError::Lost(_));
    match e.into_core_for(&st.sql) {
        CoreError::Db(error) => ApplyError::Db {
            origin: Some(st.origin.clone()),
            error: *error,
        },
        // The connection failed mid-transaction: the server drops the uncommitted work with it.
        other if lost => ApplyError::Session(format!("{other}; nothing was applied")),
        other => ApplyError::Session(other.to_string()),
    }
}

/// How many rows the server matched, and the first row when it returned any.
fn matched(outcome: &Outcome) -> (u64, Option<&Vec<Option<String>>>) {
    match outcome {
        Outcome::Rows { rows, .. } => (rows.len() as u64, rows.first()),
        Outcome::Done { affected_rows, .. } => (*affected_rows, None),
    }
}

async fn run_once(
    conn: &mut Connection,
    plan: &EditPlan,
    opts: ApplyOptions,
    attempt: u32,
) -> Attempt {
    if let Err(e) = conn.run("START TRANSACTION", &[], None).await {
        return Attempt::Fail(ApplyError::Session(e.to_string()));
    }
    let mut applied = ApplyOutcome {
        statements: plan.statements.len(),
        attempts: attempt,
        inserted: Vec::new(),
    };
    for st in &plan.statements {
        let outcome = match conn.run(&st.sql, &st.params, None).await {
            Ok(o) => o,
            Err(e) => {
                rollback(conn).await;
                if is_retryable(&e) {
                    return Attempt::Retry;
                }
                return Attempt::Fail(failure(e, st));
            }
        };
        let (count, returned) = matched(&outcome);
        if count != st.expect_rows as u64 {
            rollback(conn).await;
            return Attempt::Fail(ApplyError::Conflict {
                origin: st.origin.clone(),
            });
        }
        let ChangeRef::Insert(id) = &st.origin else {
            continue;
        };
        if st.kind != StatementKind::Insert {
            continue;
        }
        let row = match (&st.fetch_after, returned) {
            (_, Some(row)) => Some(row.clone()),
            (Some(fetch), None) => match read_back(conn, fetch, &outcome).await {
                Ok(row) => row,
                Err(e) => {
                    rollback(conn).await;
                    if is_retryable(&e) {
                        return Attempt::Retry;
                    }
                    return Attempt::Fail(failure(e, st));
                }
            },
            (None, None) => None,
        };
        if let Some(row) = row {
            applied.inserted.push((*id, row));
        }
    }

    match opts.chaos {
        Chaos::KillBeforeCommit => {
            let _ = conn.kill_handle().kill_connection().await;
        }
        Chaos::SerializationFailures(n) if attempt <= n => {
            rollback(conn).await;
            return Attempt::Retry;
        }
        _ => {}
    }

    match conn.run("COMMIT", &[], None).await {
        Ok(_) => Attempt::Done(applied),
        Err(e) if is_retryable(&e) => {
            rollback(conn).await;
            Attempt::Retry
        }
        Err(e) if is_connection_loss(&e) => Attempt::Fail(ApplyError::Ambiguous(e.to_string())),
        // A definite refusal by the server (a deferred check, a full disk): nothing was applied.
        Err(e) => {
            rollback(conn).await;
            match e.into_core_for("COMMIT") {
                CoreError::Db(error) => Attempt::Fail(ApplyError::Db {
                    origin: None,
                    error: *error,
                }),
                other => Attempt::Fail(ApplyError::Session(other.to_string())),
            }
        }
    }
}

/// The inserted row, read inside the transaction. `None` when the key was meant to come from
/// `LAST_INSERT_ID()` and the insert generated none: that value would belong to an earlier insert.
async fn read_back(
    conn: &mut Connection,
    fetch: &FetchAfter,
    inserted: &Outcome,
) -> Result<Option<Vec<Option<String>>>, MySqlError> {
    if fetch.use_last_insert_id
        && !matches!(
            inserted,
            Outcome::Done {
                last_insert_id: Some(id),
                ..
            } if *id != 0
        )
    {
        return Ok(None);
    }
    match conn.run(&fetch.sql, &fetch.params, Some(1)).await? {
        Outcome::Rows { mut rows, .. } if !rows.is_empty() => Ok(Some(rows.swap_remove(0))),
        _ => Ok(None),
    }
}
