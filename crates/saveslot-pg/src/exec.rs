//! Single-statement execution for the SQL editor: bounded row fetch, command tags, notices and
//! transaction tracking.
//!
//! Row-returning statements (`SELECT`, `WITH`, `VALUES`, `TABLE`) are wrapped as
//! `SELECT * FROM (<stmt>) LIMIT n+1` so `SELECT generate_series(1, 10_000_000)` never buffers more
//! than `max_rows` rows (ADR-003: dropping an extended-protocol stream wedges the connection, so a
//! stream cannot be used; CockroachDB cursors are evaluated eagerly and ignore wire cancels).
//! Everything else runs as a plain simple query. A statement with bound values (ADR-029) takes the
//! extended protocol instead, see [`run_bound`].

use std::sync::{Arc, Mutex};
use std::time::Instant;

use saveslot_core::sql::{command_tag, is_cursorable, split, unsupported_reason};
use saveslot_core::{
    Binds, Cell, ColumnMeta, DbError, ExecOptions, ExecResult, Notice, ResultSet, StatementOutcome,
    TxStatus,
};
use tokio_postgres::types::{Kind, ToSql, Type};
use tokio_postgres::{Client, SimpleQueryMessage};

pub type NoticeQueue = Arc<Mutex<Vec<Notice>>>;

pub(crate) fn to_db_error(e: &tokio_postgres::Error, sql: &str) -> Option<DbError> {
    let db = e.as_db_error()?;
    // CockroachDB sends no protocol position for syntax errors; recover it from the DETAIL caret.
    let position = match db.position() {
        Some(tokio_postgres::error::ErrorPosition::Original(p)) => Some(*p),
        // An error inside a function body may name a place in a query of its own.
        Some(tokio_postgres::error::ErrorPosition::Internal { position, query }) => sql
            .find(query.as_str())
            .map(|at| sql[..at].chars().count() as u32 + *position),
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
    binds: &Binds,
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
    } else if !binds.is_empty() {
        let out = run_bound(client, sql, binds, opts.max_rows).await;
        *tx = probe_tx(client, crdb).await;
        out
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
                origin: crate::exec::origin_of(c),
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

fn is_text_like(t: &Type) -> bool {
    matches!(
        *t,
        Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME | Type::UNKNOWN
    )
}

/// The type to cast a text value to so the server reads it as `t`.
fn cast_type_name(t: &Type) -> String {
    if is_text_like(t) {
        return "text".into();
    }
    if let Kind::Array(inner) = t.kind() {
        return format!("{}[]", cast_type_name(inner));
    }
    if t.schema() == "pg_catalog"
        && t.name()
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return t.name().to_owned();
    }
    match (
        saveslot_core::sql::quote_ident(t.schema()),
        saveslot_core::sql::quote_ident(t.name()),
    ) {
        (Ok(s), Ok(n)) => format!("{s}.{n}"),
        _ => "text".into(),
    }
}

fn plain_error(code: &str, message: String) -> StatementOutcome {
    StatementOutcome::Error(DbError {
        sqlstate: code.into(),
        severity: "ERROR".into(),
        message,
        detail: None,
        hint: None,
        position: None,
        context: None,
    })
}

/// Run a statement whose `$n` placeholders are bound to `binds` (ADR-029).
///
/// Values travel as text and are cast on the server: each `$n` becomes `$n::text::<type>`, the
/// type being what the server itself infers for the placeholder, or the editor's hint when the
/// server cannot tell. Result columns are cast to text inside a `WITH` wrapper that also applies
/// the row limit, because the extended protocol returns binary values (ADR-003). Error positions
/// refer to the rewritten text, so they are dropped.
async fn run_bound(
    client: &Client,
    sql: &str,
    binds: &Binds,
    max_rows: Option<usize>,
) -> StatementOutcome {
    let casts = placeholder_casts(client, sql, binds).await;
    run_cast(client, sql, binds, &casts, max_rows, false).await
}

/// The type each placeholder of `sql` is cast to. Inside a transaction this can end it: the server
/// may refuse the statement as it is.
pub(crate) async fn placeholder_casts(
    client: &Client,
    sql: &str,
    binds: &Binds,
) -> Vec<Option<String>> {
    let n = binds.values.len();
    match client.prepare(sql).await {
        Ok(st) if st.params().len() == n => st
            .params()
            .iter()
            .map(|t| Some(cast_type_name(t)))
            .collect(),
        _ => (0..n)
            .map(|i| binds.hints.get(i).cloned().flatten())
            .collect(),
    }
}

/// The rest of [`run_bound`], which refuses two kinds of statements. `lenient` runs them: one with
/// two result columns of one name, and one whose result cannot be cast to text, such as `CALL`; of
/// that it says only that it ran.
pub(crate) async fn run_cast(
    client: &Client,
    sql: &str,
    binds: &Binds,
    casts: &[Option<String>],
    max_rows: Option<usize>,
    lenient: bool,
) -> StatementOutcome {
    let body = saveslot_core::cast_placeholders(sql, casts);
    let no_position = |mut o: StatementOutcome| {
        if let StatementOutcome::Error(d) = &mut o {
            d.position = None;
        }
        o
    };
    let st = match client.prepare(&body).await {
        Ok(st) => st,
        Err(e) => return no_position(error_outcome(&e, &body)),
    };
    let refs: Vec<&(dyn ToSql + Sync)> = binds
        .values
        .iter()
        .map(|v| v as &(dyn ToSql + Sync))
        .collect();
    if st.columns().is_empty() {
        return match client.execute(&st, &refs).await {
            Ok(affected) => StatementOutcome::Command {
                tag: command_tag(sql, affected),
                rows_affected: affected,
            },
            Err(e) => no_position(error_outcome(&e, &body)),
        };
    }
    let columns: Vec<ColumnMeta> = st
        .columns()
        .iter()
        .map(|c| ColumnMeta {
            name: c.name().to_owned(),
            type_oid: c.type_().oid(),
            type_name: Some(c.type_().name().to_owned()),
            origin: crate::exec::origin_of(c),
        })
        .collect();
    let first_kw = split(sql)
        .first()
        .map(|s| s.first_keyword.clone())
        .unwrap_or_default();
    let wrappable = is_cursorable(&first_kw)
        || matches!(
            first_kw.as_str(),
            "INSERT" | "UPDATE" | "DELETE" | "UPSERT" | "MERGE"
        );
    let all_text = st.columns().iter().all(|c| is_text_like(c.type_()));
    let run_st = if wrappable {
        let mut seen = std::collections::HashSet::new();
        if !lenient && let Some(dup) = columns.iter().find(|c| !seen.insert(c.name.as_str())) {
            return plain_error(
                "42701",
                format!(
                    "The result has two columns named \"{}\". Give them different names (AS) to run this statement with parameters.",
                    dup.name
                ),
            );
        }
        // By number, so that a name never has to be quoted, nor be there once.
        let names: Vec<String> = (1..=columns.len()).map(|i| format!("c{i}")).collect();
        let list: Vec<String> = names.iter().map(|n| format!("{n}::text")).collect();
        let limit = max_rows
            .map(|m| format!(" LIMIT {}", m.saturating_add(1)))
            .unwrap_or_default();
        let wrapped = format!(
            "WITH saveslot_t ({}) AS (\n{}\n) SELECT {} FROM saveslot_t{limit}",
            names.join(", "),
            body.trim().trim_end_matches(';').trim_end(),
            list.join(", ")
        );
        match client.prepare(&wrapped).await {
            Ok(w) => w,
            Err(e) => return no_position(error_outcome(&e, &wrapped)),
        }
    } else if all_text {
        st
    } else if lenient {
        return match client.query(&st, &refs).await {
            Ok(rows) => StatementOutcome::Command {
                tag: command_tag(sql, rows.len() as u64),
                rows_affected: rows.len() as u64,
            },
            Err(e) => no_position(error_outcome(&e, &body)),
        };
    } else {
        return plain_error(
            "0A000",
            "This statement returns values SaveSlot cannot show when it has parameters. Run it without parameters, or wrap it in a SELECT.".into(),
        );
    };
    let rows = match client.query(&run_st, &refs).await {
        Ok(r) => r,
        Err(e) => return no_position(error_outcome(&e, &body)),
    };
    let mut out = Vec::new();
    for row in &rows {
        let mut cells = Vec::with_capacity(row.len());
        for i in 0..row.len() {
            match row.try_get::<_, Option<String>>(i) {
                Ok(v) => cells.push(v.map_or(Cell::Null, Cell::text)),
                Err(e) => return no_position(error_outcome(&e, &body)),
            }
        }
        out.push(cells);
    }
    let truncated = max_rows.is_some_and(|m| out.len() > m);
    if let Some(m) = max_rows {
        out.truncate(m);
    }
    let n = out.len();
    StatementOutcome::Rows(Arc::new(ResultSet {
        columns,
        rows: out,
        truncated,
        command_tag: Some(format!("SELECT {n}")),
    }))
}

/// The table column a prepared statement's result column comes from, as the server's row
/// description says (Phase 12j). Expressions have none.
pub(crate) fn origin_of(c: &tokio_postgres::Column) -> Option<saveslot_core::ColumnOrigin> {
    Some(saveslot_core::ColumnOrigin::Oid {
        table: c.table_oid()?,
        column: c.column_id().filter(|n| *n > 0)?,
    })
}
