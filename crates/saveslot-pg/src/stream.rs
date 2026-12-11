//! Streaming export: rows leave the server as they are produced and reach the consumer in batches
//! over a bounded channel, so a slow writer slows the read (TCP back-pressure) instead of growing memory.
//!
//! Server-side cursors are not used (ADR-008: CockroachDB cursors are eager and uncancellable).
//! Instead the statement runs once through the extended protocol, wrapped so every column arrives
//! as text: `SELECT "c1"::text, … FROM (<stmt>) AS saveslot_t(c1, …)`. The wrapper also renames the
//! columns positionally, so duplicate or empty names in the user's statement cannot clash.
//!
//! The consumer owns the cancel: dropping the receiver (or an explicit cancel) stops the statement
//! with a wire cancel. Export sessions are single-purpose, so the connection is closed afterwards
//! rather than reused (a half-read extended-protocol stream is not reusable, ADR-003).

use futures_util::StreamExt;
use saveslot_core::{Cell, ColumnMeta, CoreError, StreamEvent};
use tokio::sync::mpsc;
use tokio_postgres::Client;
use tokio_postgres::types::ToSql;

use crate::session::{Canceller, to_core};

/// `BEGIN` for the export transaction. Read-only so an export can never change data; on CockroachDB
/// the opt-in snapshot reads from a follower replica (slightly stale, never contends with writers).
fn begin_sql(crdb: bool, snapshot: bool) -> &'static str {
    if crdb && snapshot {
        "BEGIN READ ONLY AS OF SYSTEM TIME follower_read_timestamp()"
    } else {
        "BEGIN READ ONLY"
    }
}

/// The statement as run: every column cast to text, columns renamed `c1…cn`.
pub(crate) fn wrap_statement(body: &str, columns: usize) -> String {
    let select: Vec<String> = (1..=columns).map(|i| format!("\"c{i}\"::text")).collect();
    let names: Vec<String> = (1..=columns).map(|i| format!("\"c{i}\"")).collect();
    // A newline before `)` keeps a trailing `-- comment` from swallowing the wrapper.
    format!(
        "SELECT {} FROM (\n{body}\n) AS saveslot_t({})",
        select.join(", "),
        names.join(", ")
    )
}

/// The statement to stream and its text parameters (`$1`, `$2`, …).
pub(crate) struct Statement<'a> {
    pub sql: &'a str,
    pub params: &'a [String],
}

pub(crate) async fn run_stream(
    client: &Client,
    crdb: bool,
    statement: Statement<'_>,
    batch_rows: usize,
    snapshot: bool,
    out: &mpsc::Sender<StreamEvent>,
    canceller: &Canceller,
) {
    let result = stream_inner(
        client,
        crdb,
        statement,
        batch_rows.max(1),
        snapshot,
        out,
        canceller,
    )
    .await;
    // Whatever happened, leave the transaction (best effort; a cancelled one is already aborted).
    let _ = client.batch_execute("ROLLBACK").await;
    let _ = match result {
        Ok(()) => out.send(StreamEvent::Done).await,
        Err(Some(e)) => out.send(StreamEvent::Failed(e)).await,
        // The consumer went away: nothing to tell it.
        Err(None) => Ok(()),
    };
}

/// `Err(None)` means the consumer dropped the stream.
async fn stream_inner(
    client: &Client,
    crdb: bool,
    Statement { sql, params }: Statement<'_>,
    batch_rows: usize,
    snapshot: bool,
    out: &mpsc::Sender<StreamEvent>,
    canceller: &Canceller,
) -> Result<(), Option<CoreError>> {
    let body = sql.trim().trim_end_matches(';').trim_end();
    client
        .batch_execute(begin_sql(crdb, snapshot))
        .await
        .map_err(|e| Some(to_core(&e)))?;
    // A long export is expected: the user's statement timeout is for interactive queries.
    client
        .batch_execute("SET LOCAL statement_timeout = 0")
        .await
        .map_err(|e| Some(to_core(&e)))?;
    let prepared = client.prepare(body).await.map_err(|e| Some(to_core(&e)))?;
    let columns: Vec<ColumnMeta> = prepared
        .columns()
        .iter()
        .map(|c| ColumnMeta {
            name: c.name().to_owned(),
            type_oid: c.type_().oid(),
            type_name: Some(c.type_().name().to_owned()),
            origin: crate::exec::origin_of(c),
        })
        .collect();
    if columns.is_empty() {
        return Err(Some(CoreError::Invalid(
            "the statement returns no columns, so there is nothing to export".into(),
        )));
    }
    let n = columns.len();
    if out.send(StreamEvent::Columns(columns)).await.is_err() {
        return Err(None);
    }

    let wrapped = wrap_statement(body, n);
    let params: Vec<&(dyn ToSql + Sync)> =
        params.iter().map(|p| p as &(dyn ToSql + Sync)).collect();
    let rows = client
        .query_raw(&wrapped, params)
        .await
        .map_err(|e| Some(to_core(&e)))?;
    futures_util::pin_mut!(rows);

    let mut batch: Vec<Vec<Cell>> = Vec::with_capacity(batch_rows);
    loop {
        let next = tokio::select! {
            r = rows.next() => r,
            // The consumer dropped the receiver: stop the statement server-side.
            () = out.closed() => {
                let _ = canceller.fire().await;
                return Err(None);
            }
        };
        match next {
            Some(Ok(row)) => {
                let mut cells = Vec::with_capacity(n);
                for i in 0..n {
                    let v: Option<String> = row.try_get(i).map_err(|e| Some(to_core(&e)))?;
                    cells.push(v.map_or(Cell::Null, Cell::text));
                }
                batch.push(cells);
                if batch.len() >= batch_rows {
                    let full = std::mem::replace(&mut batch, Vec::with_capacity(batch_rows));
                    // Awaiting a full channel is the back-pressure.
                    if out.send(StreamEvent::Rows(full)).await.is_err() {
                        let _ = canceller.fire().await;
                        return Err(None);
                    }
                }
            }
            Some(Err(e)) => return Err(Some(to_core(&e))),
            None => break,
        }
    }
    if !batch.is_empty() && out.send(StreamEvent::Rows(batch)).await.is_err() {
        return Err(None);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapper_casts_and_renames_every_column() {
        assert_eq!(
            wrap_statement("select 1 as a, 2 as a -- c", 2),
            "SELECT \"c1\"::text, \"c2\"::text FROM (\nselect 1 as a, 2 as a -- c\n) AS saveslot_t(\"c1\", \"c2\")"
        );
    }
}
