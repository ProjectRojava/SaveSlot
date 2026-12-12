//! Applying an [`EditPlan`]: one transaction, row-count checks, retry on `40001` (design §10.3).
//!
//! Algorithm: `BEGIN`; run each statement with its text parameters and require exactly the expected
//! row count (otherwise `ROLLBACK` + conflict); on a database error `ROLLBACK`; `COMMIT`.
//! SQLSTATE `40001` (a serialization failure, common on CockroachDB) restarts the whole transaction
//! with exponential backoff and jitter. A failure *around the commit itself* (connection lost,
//! `40003`, "result is ambiguous") is reported as [`ApplyError::Ambiguous`] and **never retried**:
//! the changes may or may not have been applied.

use std::time::Duration;

use saveslot_core::{
    ApplyError, ApplyOptions, ApplyOutcome, ChangeRef, Chaos, EditPlan, StatementKind,
};
use tokio_postgres::Client;
use tokio_postgres::types::ToSql;

use crate::exec::to_db_error;

enum Attempt {
    Done(ApplyOutcome),
    Retry,
    Fail(ApplyError),
}

#[allow(clippy::result_large_err)]
pub async fn apply_plan(
    client: &Client,
    crdb: bool,
    plan: &EditPlan,
    opts: ApplyOptions,
) -> Result<ApplyOutcome, ApplyError> {
    let max = opts.max_attempts.max(1);
    for attempt in 1..=max {
        match run_once(client, crdb, plan, opts, attempt).await {
            Attempt::Done(mut o) => {
                o.attempts = attempt;
                return Ok(o);
            }
            Attempt::Fail(e) => return Err(e),
            Attempt::Retry if attempt == max => {
                return Err(ApplyError::RetriesExhausted { attempts: attempt });
            }
            Attempt::Retry => tokio::time::sleep(backoff(attempt)).await,
        }
    }
    Err(ApplyError::RetriesExhausted { attempts: max })
}

/// 10 ms doubling to 500 ms, plus up to 50% jitter.
pub(crate) fn backoff(attempt: u32) -> Duration {
    let base = (10u64 << (attempt - 1).min(6)).min(500);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos()) as u64;
    Duration::from_millis(base + nanos % (base / 2 + 1))
}

pub(crate) async fn rollback(client: &Client) {
    let _ = client.simple_query("ROLLBACK").await;
}

pub(crate) fn is_retryable(e: &tokio_postgres::Error) -> bool {
    e.as_db_error().is_some_and(|d| d.code().code() == "40001")
}

async fn run_once(
    client: &Client,
    crdb: bool,
    plan: &EditPlan,
    opts: ApplyOptions,
    attempt: u32,
) -> Attempt {
    if let Err(e) = client.simple_query("BEGIN").await {
        return Attempt::Fail(ApplyError::Session(e.to_string()));
    }
    let mut outcome = ApplyOutcome {
        statements: plan.statements.len(),
        attempts: attempt,
        inserted: Vec::new(),
    };
    for st in &plan.statements {
        let params: Vec<&(dyn ToSql + Sync)> =
            st.params.iter().map(|p| p as &(dyn ToSql + Sync)).collect();
        match client.query(&st.sql, &params).await {
            Ok(rows) => {
                if rows.len() != st.expect_rows {
                    rollback(client).await;
                    return Attempt::Fail(ApplyError::Conflict {
                        origin: st.origin.clone(),
                    });
                }
                if st.kind == StatementKind::Insert
                    && let ChangeRef::Insert(id) = &st.origin
                    && let Some(row) = rows.first()
                {
                    let vals = (0..row.len())
                        .map(|i| row.try_get::<_, Option<String>>(i).ok().flatten())
                        .collect();
                    outcome.inserted.push((*id, vals));
                }
            }
            Err(e) => {
                rollback(client).await;
                if is_retryable(&e) {
                    return Attempt::Retry;
                }
                return Attempt::Fail(match to_db_error(&e, &st.sql) {
                    Some(error) => ApplyError::Db {
                        origin: Some(st.origin.clone()),
                        error,
                    },
                    // The connection itself failed mid-transaction: nothing was committed, but we cannot say more.
                    None => ApplyError::Session(e.to_string()),
                });
            }
        }
    }

    match opts.chaos {
        Chaos::KillBeforeCommit => {
            let kill = if crdb {
                "CANCEL SESSION (SELECT session_id FROM [SHOW session_id])"
            } else {
                "SELECT pg_terminate_backend(pg_backend_pid())"
            };
            let _ = client.simple_query(kill).await;
        }
        Chaos::SerializationFailures(n) if attempt <= n => {
            rollback(client).await;
            return Attempt::Retry;
        }
        _ => {}
    }

    match client.simple_query("COMMIT").await {
        Ok(_) => Attempt::Done(outcome),
        Err(e) if is_retryable(&e) => {
            rollback(client).await;
            Attempt::Retry
        }
        Err(e) => match e.as_db_error() {
            Some(d)
                if d.code().code() == "40003"
                    || d.message().to_lowercase().contains("ambiguous") =>
            {
                Attempt::Fail(ApplyError::Ambiguous(d.message().to_owned()))
            }
            // A deferred constraint failing at COMMIT is a definite failure with a database error.
            Some(_) => {
                rollback(client).await;
                match to_db_error(&e, "COMMIT") {
                    Some(error) => Attempt::Fail(ApplyError::Db {
                        origin: None,
                        error,
                    }),
                    None => Attempt::Fail(ApplyError::Session(e.to_string())),
                }
            }
            // Connection-level failure at COMMIT: it may have been applied.
            None => Attempt::Fail(ApplyError::Ambiguous(e.to_string())),
        },
    }
}
