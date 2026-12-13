//! A SQL script with rows in it (Phase 14l, IO-9): statements and table data written to one file,
//! streamed from the session. Like the export pipeline, the file half runs on its own thread
//! behind a bounded channel, so memory holds a few batches however many rows there are.

use std::io::{self, Write};
use std::sync::atomic::Ordering;

use futures_channel::{mpsc, oneshot};
use futures_util::StreamExt as _;
use saveslot_core::{Cell, ColumnMeta, StreamEvent};
use saveslot_pg::SessionHandle;

use crate::TransferError;
use crate::format::{RowWriter as _, SqlKind, SqlOptions, SqlWriter};
use crate::import::block_on;
use crate::pipeline::{BATCH_ROWS, Control, QUEUE_BATCHES};

/// One piece of the script, in order.
#[derive(Debug, Clone)]
pub enum ScriptPart {
    /// Written as it is.
    Text(String),
    /// The rows `query` returns, as `INSERT` statements.
    Insert { query: String, options: SqlOptions },
    /// The rows `query` returns, as `COPY … FROM stdin` data. `target` is the quoted table and
    /// column list.
    Copy { query: String, target: String },
}

#[derive(Debug, Clone)]
enum Layout {
    Insert(SqlOptions),
    Copy(String),
}

enum Msg {
    Text(String),
    Begin(Layout, Vec<ColumnMeta>),
    Rows(Vec<Vec<Cell>>),
    End,
    Finish,
}

/// A value in `COPY`'s text format.
fn copy_field(cell: &Cell, out: &mut String) {
    match cell {
        Cell::Null => out.push_str("\\N"),
        Cell::Text(text) => {
            for c in text.chars() {
                match c {
                    '\\' => out.push_str("\\\\"),
                    '\t' => out.push_str("\\t"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    other => out.push(other),
                }
            }
        }
    }
}

enum Table<'a> {
    Insert(Box<SqlWriter<&'a mut Vec<u8>>>),
    Copy,
}

fn write_table<W: Write>(
    rx: &mut mpsc::Receiver<Msg>,
    out: &mut W,
    layout: Layout,
    columns: &[ColumnMeta],
    control: &Control,
) -> Result<(), TransferError> {
    // Formatted a batch at a time, so the SQL writer's own buffering stays per batch.
    let mut bytes = Vec::new();
    let mut inserts = match &layout {
        Layout::Insert(options) => Some(options.clone()),
        Layout::Copy(target) => {
            writeln!(out, "COPY {target} FROM stdin;").map_err(TransferError::Write)?;
            None
        }
    };
    loop {
        match receive(rx, control)? {
            Msg::Rows(rows) => {
                bytes.clear();
                {
                    let mut table = match &mut inserts {
                        Some(options) => {
                            let mut w =
                                SqlWriter::new(&mut bytes, SqlKind::Insert, options.clone());
                            w.begin(columns).map_err(TransferError::Write)?;
                            Table::Insert(Box::new(w))
                        }
                        None => Table::Copy,
                    };
                    match &mut table {
                        Table::Insert(w) => {
                            w.write_rows(&rows).map_err(TransferError::Write)?;
                            w.finish().map_err(TransferError::Write)?;
                        }
                        Table::Copy => {}
                    }
                }
                if inserts.is_none() {
                    let mut line = String::new();
                    for row in &rows {
                        line.clear();
                        for (i, cell) in row.iter().enumerate() {
                            if i > 0 {
                                line.push('\t');
                            }
                            copy_field(cell, &mut line);
                        }
                        line.push('\n');
                        bytes.extend_from_slice(line.as_bytes());
                    }
                }
                out.write_all(&bytes).map_err(TransferError::Write)?;
                control.rows.fetch_add(rows.len() as u64, Ordering::Relaxed);
            }
            Msg::End => break,
            _ => return Err(TransferError::Protocol("a table did not end".into())),
        }
    }
    if inserts.is_none() {
        writeln!(out, "\\.").map_err(TransferError::Write)?;
    }
    writeln!(out).map_err(TransferError::Write)
}

/// The sender going away without `Finish` means the script was abandoned.
fn receive(rx: &mut mpsc::Receiver<Msg>, control: &Control) -> Result<Msg, TransferError> {
    match block_on(rx.next()) {
        Some(m) if !control.cancelled() => Ok(m),
        _ => Err(TransferError::Cancelled),
    }
}

fn write_file<W: Write>(
    mut rx: mpsc::Receiver<Msg>,
    out: &mut W,
    control: &Control,
) -> Result<(), TransferError> {
    loop {
        match receive(&mut rx, control)? {
            Msg::Text(text) => out
                .write_all(text.as_bytes())
                .map_err(TransferError::Write)?,
            Msg::Begin(layout, columns) => {
                write_table(&mut rx, out, layout, &columns, control)?;
            }
            Msg::Finish => return Ok(()),
            _ => return Err(TransferError::Protocol("rows outside a table".into())),
        }
    }
}

async fn send(tx: &mut mpsc::Sender<Msg>, msg: Msg) -> bool {
    let ready = std::future::poll_fn(|cx| tx.poll_ready(cx)).await;
    ready.and_then(|()| tx.start_send(msg)).is_ok()
}

async fn feed(
    session: &SessionHandle,
    parts: Vec<ScriptPart>,
    tx: &mut mpsc::Sender<Msg>,
    control: &Control,
) -> Result<(), TransferError> {
    for part in parts {
        if control.cancelled() {
            return Err(TransferError::Cancelled);
        }
        let (query, layout) = match part {
            ScriptPart::Text(text) => {
                if !send(tx, Msg::Text(text)).await {
                    return Ok(());
                }
                continue;
            }
            ScriptPart::Insert { query, options } => (query, Layout::Insert(options)),
            ScriptPart::Copy { query, target } => (query, Layout::Copy(target)),
        };
        let mut stream = session
            .stream(&query, Vec::new(), BATCH_ROWS, false)
            .await
            .map_err(TransferError::Source)?;
        let mut began = false;
        loop {
            let msg = match stream.next().await {
                StreamEvent::Columns(columns) => {
                    began = true;
                    Msg::Begin(layout.clone(), columns)
                }
                StreamEvent::Rows(rows) if began => Msg::Rows(rows),
                StreamEvent::Rows(_) => {
                    return Err(TransferError::Protocol(
                        "rows arrived before the columns".into(),
                    ));
                }
                StreamEvent::Done => break,
                StreamEvent::Failed(_) if control.cancelled() => {
                    return Err(TransferError::Cancelled);
                }
                StreamEvent::Failed(e) => return Err(TransferError::Source(e)),
            };
            // The writer stopped: its own error says why.
            if !send(tx, msg).await {
                return Ok(());
            }
            if control.cancelled() {
                return Err(TransferError::Cancelled);
            }
        }
        if began && !send(tx, Msg::End).await {
            return Ok(());
        }
    }
    send(tx, Msg::Finish).await;
    Ok(())
}

/// Write `parts` to `out`, reading table rows from `session`. `commit` is called only after
/// everything was written; on a failure or a cancel nothing is committed.
pub async fn write_sql_script<W, C>(
    session: &SessionHandle,
    parts: Vec<ScriptPart>,
    mut out: W,
    control: &Control,
    commit: C,
) -> Result<(), TransferError>
where
    W: Write + Send + 'static,
    C: FnOnce(W) -> io::Result<()> + Send + 'static,
{
    let (mut tx, rx) = mpsc::channel(QUEUE_BATCHES - 1);
    let (done_tx, done_rx) = oneshot::channel();
    // Set when the session's half fails, so the thread does not commit what it has.
    let stop = control.clone();
    std::thread::Builder::new()
        .name("saveslot-sql-writer".into())
        .spawn(move || {
            let written = write_file(rx, &mut out, &stop)
                .and_then(|()| commit(out).map_err(TransferError::Write));
            let _ = done_tx.send(written);
        })
        .map_err(TransferError::Write)?;
    let fed = feed(session, parts, &mut tx, control).await;
    drop(tx);
    let written = done_rx.await.unwrap_or_else(|_| {
        Err(TransferError::Write(io::Error::other(
            "the file writer thread stopped",
        )))
    });
    fed.and(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(messages: Vec<Msg>) -> (Result<(), TransferError>, String) {
        let (mut tx, rx) = mpsc::channel(messages.len());
        for m in messages {
            assert!(tx.try_send(m).is_ok());
        }
        drop(tx);
        let mut out = Vec::new();
        let done = write_file(rx, &mut out, &Control::default());
        (done, String::from_utf8(out).expect("UTF-8"))
    }

    #[test]
    fn copy_data_is_framed_for_psql() {
        let (done, text) = written(vec![
            Msg::Text("BEFORE;\n".into()),
            Msg::Begin(
                Layout::Copy("\"s\".\"t\" (\"a\", \"b\")".into()),
                Vec::new(),
            ),
            Msg::Rows(vec![vec![Cell::text("1"), Cell::Null]]),
            Msg::End,
            Msg::Text("AFTER;\n".into()),
            Msg::Finish,
        ]);
        assert!(done.is_ok(), "{done:?}");
        assert_eq!(
            text,
            "BEFORE;\nCOPY \"s\".\"t\" (\"a\", \"b\") FROM stdin;\n1\t\\N\n\\.\n\nAFTER;\n"
        );
    }

    #[test]
    fn an_abandoned_script_is_not_complete() {
        let (done, _) = written(vec![Msg::Text("BEFORE;\n".into())]);
        assert!(matches!(done, Err(TransferError::Cancelled)), "{done:?}");
    }

    #[test]
    fn copy_values_are_escaped() {
        let mut out = String::new();
        copy_field(&Cell::text("a\tb\nc\\d"), &mut out);
        out.push(' ');
        copy_field(&Cell::Null, &mut out);
        assert_eq!(out, "a\\tb\\nc\\\\d \\N");
    }
}
