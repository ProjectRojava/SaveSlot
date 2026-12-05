//! Single-statement execution for the SQL editor: bounded row fetch, command tags, notices and
//! transaction tracking.
//!
//! Row-returning statements (`SELECT`, `WITH`, `VALUES`, `TABLE`) are wrapped as
//! `SELECT * FROM (<stmt>) LIMIT n+1` so `SELECT generate_series(1, 10_000_000)` never buffers more
//! than `max_rows` rows (ADR-003: dropping an extended-protocol stream wedges the connection, so a
//! stream cannot be used; CockroachDB cursors are evaluated eagerly and ignore wire cancels).
//! Everything else runs as a plain simple query.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use saveslot_core::sql::{command_tag, is_cursorable, split, unsupported_reason};
use saveslot_core::{
    Cell, ColumnMeta, DbError, ExecOptions, ExecResult, Notice, ResultSet, StatementOutcome,
    TxStatus,
};
use tokio_postgres::{Client, SimpleQueryMessage};

pub type NoticeQueue = Arc<Mutex<Vec<Notice>>>;

pub(crate) fn to_db_error(e: &tokio_postgres::Error, sql: &str) -> Option<DbError> {
    let db = e.as_db_error()?;
    // CockroachDB sends no protocol position for syntax errors; recover it from the DETAIL caret.
    let position = match db.position() {
        Some(tokio_postgres::error::ErrorPosition::Original(p)) => Some(*p),
        _ => db
            .detail()
            .and_then(|d| saveslot_core::sql::position_from_crdb_detail(d, sql)),
    };
    Some(DbError {
        sqlstate: db.code().code().to_owned(),
        severity: db.severity().to_owned(),
        message: db.message().to_owned(),
        detail: db.detail().map(str::to_owned),
        hint: db.hint().map(str::to_owned),
        position,
        context: db.where_().map(str::to_owned),
    })
}

fn error_outcome(e: &tokio_postgres::Error, sql: &str) -> StatementOutcome {
    StatementOutcome::Error(to_db_error(e, sql).unwrap_or_else(|| DbError {
        sqlstate: "08006".into(),
        severity: "ERROR".into(),
        message: e.to_string(),
        detail: std::error::Error::source(e).map(|s| s.to_string()),
        hint: None,
        position: None,
        context: None,
    }))
}

/// Run one statement. `tx` is the session's current transaction state and is updated.
pub async fn exec_statement(
    client: &Client,
    crdb: bool,
    notices: &NoticeQueue,
    tx: &mut TxStatus,
    sql: &str,
    opts: ExecOptions,
) -> ExecResult {
    let started = Instant::now();
    let first_kw = split(sql)
        .first()
        .map(|s| s.first_keyword.clone())
        .unwrap_or_default();

    let outcome = if let Some(reason) = unsupported_reason(sql) {
        StatementOutcome::Error(DbError {
            sqlstate: "0A000".into(),
            severity: "ERROR".into(),
            message: reason.into(),
            detail: None,
            hint: None,
            position: None,
            context: None,
        })
    } else if opts.max_rows.is_some() && is_cursorable(&first_kw) && *tx != TxStatus::Failed {
        run_limited(client, crdb, tx, sql, opts.max_rows.unwrap_or(usize::MAX)).await
    } else {
        let out = run_plain(client, sql, opts.max_rows).await;
        *tx = probe_tx(client, crdb).await;
        out
    };

    let notices = std::mem::take(&mut *notices.lock().unwrap_or_else(|e| e.into_inner()));
    ExecResult {
        outcome,
        elapsed: started.elapsed(),
        notices,
        tx: *tx,
    }
}

/// Plain execution. With `max_rows` the buffered rows are capped (a hard client cap; the server
/// still produced them all).
async fn run_plain(client: &Client, sql: &str, max_rows: Option<usize>) -> StatementOutcome {
    let msgs = match client.simple_query(sql).await {
        Ok(m) => m,
        Err(e) => return error_outcome(&e, sql),
    };
    let mut columns: Option<Vec<ColumnMeta>> = None;
    let mut rows = Vec::new();
    let mut truncated = false;
    let mut affected = 0u64;
    for m in msgs {
        match m {
            SimpleQueryMessage::RowDescription(cols) => {
                columns = Some(
                    cols.iter()
                        .map(|c| ColumnMeta {
                            name: c.name().to_owned(),
                            type_oid: 0,
                            type_name: None,
                            origin: None,
                        })
                        .collect(),
                );
            }
            SimpleQueryMessage::Row(r) => {
                if max_rows.is_some_and(|m| rows.len() >= m) {
                    truncated = true;
                    continue;
                }
                rows.push(
                    (0..r.len())
                        .map(|i| r.get(i).map_or(Cell::Null, Cell::text))
                        .collect::<Vec<_>>(),
                );
            }
            SimpleQueryMessage::CommandComplete(n) => affected = n,
            _ => {}
        }
    }
    match columns {
        Some(columns) => StatementOutcome::Rows(Arc::new(ResultSet {
            columns,
            rows,
            truncated,
            command_tag: Some(format!("SELECT {affected}")),
        })),
        None => StatementOutcome::Command {
            tag: command_tag(sql, affected),
            rows_affected: affected,
        },
    }
}

/// Prefix of the bounded wrapper; error positions inside the user's statement are shifted by its length.
const WRAP_PREFIX: &str = "SELECT * FROM (\n";

/// Bounded fetch for row-returning statements: `SELECT * FROM (<stmt>\n) AS t LIMIT n+1`.
///
/// The server stops producing rows after `n+1`, nothing is buffered beyond that, the statement is a
/// perfectly ordinary one (so a wire cancel reaches it on both servers and no transaction/savepoint
/// wrapper is needed). If the wrapper itself is the problem (data-modifying `WITH`, duplicate column
/// names, …) the statement is run as written instead.
async fn run_limited(
    client: &Client,
    crdb: bool,
    tx: &mut TxStatus,
    sql: &str,
    max_rows: usize,
) -> StatementOutcome {
    let body = sql.trim().trim_end_matches(';').trim_end();
    // Types for the result columns; a failure here is ignored (the statement is run for real below).
    let types: Option<Vec<ColumnMeta>> = client.prepare(body).await.ok().map(|st| {
        st.columns()
            .iter()
            .map(|c| ColumnMeta {
                name: c.name().to_owned(),
                type_oid: c.type_().oid(),
                type_name: Some(c.type_().name().to_owned()),
                origin: None,
            })
            .collect()
    });

    // A newline before `)` keeps a trailing `-- comment` from swallowing the wrapper.
    let wrapped = format!(
        "{WRAP_PREFIX}{body}\n) AS saveslot_t LIMIT {}",
        max_rows.saturating_add(1)
    );
    let msgs = match client.simple_query(&wrapped).await {
        Ok(m) => m,
        Err(e) => {
            let wrapper_problem = e.as_db_error().is_none_or(|d| {
                let pos_in_prefix = match d.position() {
                    Some(tokio_postgres::error::ErrorPosition::Original(p)) => {
                        (*p as usize) <= WRAP_PREFIX.chars().count()
                    }
                    _ => false,
                };
                matches!(d.code().code(), "0A000" | "42701" | "42712" | "42P09") || pos_in_prefix
            });
            if wrapper_problem {
                let out = run_plain(client, sql, Some(max_rows)).await;
                *tx = probe_tx(client, crdb).await;
                return out;
            }
            // A genuine error: report it with the position mapped back into the user's statement.
            let mut out = error_outcome(&e, &wrapped);
            if let StatementOutcome::Error(d) = &mut out
                && let Some(p) = d.position
            {
                d.position = (p as usize)
                    .checked_sub(WRAP_PREFIX.chars().count())
                    .filter(|p| *p >= 1)
                    .map(|p| p as u32);
            }
            *tx = probe_tx(client, crdb).await;
            return out;
        }
    };

    let mut columns: Vec<ColumnMeta> = types.unwrap_or_default();
    let mut rows = Vec::new();
    for m in msgs {
        match m {
            SimpleQueryMessage::RowDescription(cols) if columns.len() != cols.len() => {
                columns = cols
                    .iter()
                    .map(|c| ColumnMeta {
                        name: c.name().to_owned(),
                        type_oid: 0,
                        type_name: None,
                        origin: None,
                    })
                    .collect();
            }
            SimpleQueryMessage::Row(r) => {
                rows.push(
                    (0..r.len())
                        .map(|i| r.get(i).map_or(Cell::Null, Cell::text))
                        .collect::<Vec<_>>(),
                );
            }
            _ => {}
        }
    }
    let truncated = rows.len() > max_rows;
    rows.truncate(max_rows);
    let n = rows.len();
    StatementOutcome::Rows(Arc::new(ResultSet {
        columns,
        rows,
        truncated,
        command_tag: Some(format!("SELECT {n}")),
    }))
}

/// Ask the server whether we are inside a transaction block. `now()` is the transaction start and
/// `statement_timestamp()` the statement start, so they differ only after an earlier statement of
/// the same transaction. A failed transaction refuses the probe with SQLSTATE `25P02`.
pub async fn probe_tx(client: &Client, crdb: bool) -> TxStatus {
    if crdb {
        // CockroachDB answers directly: NoTxn / Open / Aborted.
        return match client.simple_query("show transaction status").await {
            Ok(msgs) => {
                let v = msgs.iter().find_map(|m| match m {
                    SimpleQueryMessage::Row(r) => r.get(0).map(str::to_owned),
                    _ => None,
                });
                match v.as_deref() {
                    Some("Open") => TxStatus::InTransaction,
                    Some("Aborted") => TxStatus::Failed,
                    _ => TxStatus::Idle,
                }
            }
            Err(e) if e.as_db_error().is_some_and(|d| d.code().code() == "25P02") => {
                TxStatus::Failed
            }
            Err(_) => TxStatus::Idle,
        };
    }
    match client
        .simple_query("select (now() <> statement_timestamp())::text")
        .await
    {
        Ok(msgs) => {
            let in_tx = msgs
                .iter()
                .any(|m| matches!(m, SimpleQueryMessage::Row(r) if r.get(0) == Some("true")));
            if in_tx {
                TxStatus::InTransaction
            } else {
                TxStatus::Idle
            }
        }
        Err(e) if e.as_db_error().is_some_and(|d| d.code().code() == "25P02") => TxStatus::Failed,
        Err(_) => TxStatus::Idle,
    }
}
