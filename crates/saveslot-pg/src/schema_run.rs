//! Running a schema change on PostgreSQL or CockroachDB (ADR-059). Atomic: one transaction,
//! restarted on `40001`. Otherwise one statement at a time in autocommit, stopping at the first
//! failure. Anything that leaves it unknown whether a commit happened is `Ambiguous` and is never
//! retried.

use saveslot_core::{Placement, SchemaError, SchemaOutcome, SchemaStatement};
use tokio_postgres::Client;

use crate::apply::{backoff, is_retryable, rollback};
use crate::exec::to_db_error;

const MAX_ATTEMPTS: u32 = 8;

fn code(e: &tokio_postgres::Error) -> Option<&str> {
    e.as_db_error().map(|d| d.code().code())
}

/// Errors after which the commit may or may not have happened. `XXA00` is CockroachDB saying the
/// transaction committed and a schema change then failed (spike S26).
fn leaves_commit_unknown(e: &tokio_postgres::Error) -> bool {
    match e.as_db_error() {
        Some(d) => {
            matches!(d.code().code(), "40003" | "XXA00")
                || d.message().to_lowercase().contains("ambiguous")
        }
        None => true,
    }
}

fn db_failure(
    e: &tokio_postgres::Error,
    sql: &str,
    statement: usize,
    applied: usize,
) -> SchemaError {
    match to_db_error(e, sql) {
        Some(error) => SchemaError::Db {
            statement,
            applied,
            error: Box::new(error),
        },
        None => SchemaError::Session(e.to_string()),
    }
}

pub(crate) async fn run_schema(
    client: &Client,
    statements: &[SchemaStatement],
    atomic: bool,
) -> Result<SchemaOutcome, SchemaError> {
    // No server generator emits one; running it as a plain statement would ignore its rows.
    if statements.iter().any(|s| s.must_return_nothing) {
        return Err(SchemaError::Session(
            "row checks are not supported on this server".into(),
        ));
    }
    if atomic {
        run_atomic(client, statements).await?;
    } else {
        run_each(client, statements).await?;
    }
    Ok(SchemaOutcome {
        statements: statements.len(),
    })
}

async fn run_each(client: &Client, statements: &[SchemaStatement]) -> Result<(), SchemaError> {
    for (n, st) in statements.iter().enumerate() {
        let mut attempt = 1;
        loop {
            let Err(e) = client.batch_execute(&st.sql).await else {
                break;
            };
            // A lone statement is its own transaction, so retrying it repeats nothing.
            if is_retryable(&e) && attempt < MAX_ATTEMPTS {
                tokio::time::sleep(backoff(attempt)).await;
                attempt += 1;
                continue;
            }
            // A cancelled schema change may carry on as a background job (CockroachDB).
            if leaves_commit_unknown(&e) || code(&e) == Some("57014") {
                return Err(SchemaError::Ambiguous {
                    applied: n,
                    message: e
                        .as_db_error()
                        .map_or_else(|| e.to_string(), |d| d.message().to_owned()),
                });
            }
            return Err(db_failure(&e, &st.sql, n, n));
        }
    }
    Ok(())
}

async fn run_atomic(client: &Client, statements: &[SchemaStatement]) -> Result<(), SchemaError> {
    let placed = |p: Placement| {
        statements
            .iter()
            .enumerate()
            .filter(move |(_, s)| s.placement == p)
    };
    let mut ran_before = false;
    for (n, st) in placed(Placement::Before) {
        if let Err(e) = client.batch_execute(&st.sql).await {
            if ran_before {
                run_after(client, statements).await;
            }
            return Err(db_failure(&e, &st.sql, n, 0));
        }
        ran_before = true;
    }
    let body = run_transaction(client, statements).await;
    match body {
        Ok(()) => {
            for (n, st) in placed(Placement::After) {
                if let Err(e) = client.batch_execute(&st.sql).await {
                    let committed = placed(Placement::Transaction).count();
                    return Err(db_failure(&e, &st.sql, n, committed));
                }
            }
            Ok(())
        }
        Err(e) => {
            if ran_before {
                run_after(client, statements).await;
            }
            Err(e)
        }
    }
}

/// Put the session back the way it was after a failed change; the failure is what gets reported.
async fn run_after(client: &Client, statements: &[SchemaStatement]) {
    for st in statements
        .iter()
        .filter(|s| s.placement == Placement::After)
    {
        let _ = client.batch_execute(&st.sql).await;
    }
}

async fn run_transaction(
    client: &Client,
    statements: &[SchemaStatement],
) -> Result<(), SchemaError> {
    'attempt: for attempt in 1..=MAX_ATTEMPTS {
        if let Err(e) = client.batch_execute("BEGIN").await {
            return Err(SchemaError::Session(e.to_string()));
        }
        for (n, st) in statements
            .iter()
            .enumerate()
            .filter(|(_, s)| s.placement == Placement::Transaction)
        {
            if let Err(e) = client.batch_execute(&st.sql).await {
                rollback(client).await;
                if is_retryable(&e) {
                    tokio::time::sleep(backoff(attempt)).await;
                    continue 'attempt;
                }
                return Err(db_failure(&e, &st.sql, n, 0));
            }
        }
        match client.batch_execute("COMMIT").await {
            Ok(()) => return Ok(()),
            Err(e) if is_retryable(&e) => {
                rollback(client).await;
                tokio::time::sleep(backoff(attempt)).await;
            }
            Err(e) if leaves_commit_unknown(&e) => {
                return Err(SchemaError::Ambiguous {
                    applied: 0,
                    message: e.to_string(),
                });
            }
            Err(e) => {
                rollback(client).await;
                return Err(db_failure(&e, "COMMIT", statements.len(), 0));
            }
        }
    }
    Err(SchemaError::RetriesExhausted {
        attempts: MAX_ATTEMPTS,
    })
}
