//! Running statements: every result set of a text, one statement with a row limit, or one result
//! set in bounded batches. `$n` markers bind through prepared statements (binary protocol); plain
//! text uses the text protocol. Both come back as text (ADR-003).

use std::pin::Pin;

use futures_util::Stream;
use mysql_async::prelude::{Protocol, Queryable};
use mysql_async::{InfileData, Params, QueryResult, Row, Value};

use crate::connect::{Connection, KillHandle};
use crate::error::MySqlError;
use crate::value::{Column, value_to_text};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultSet {
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<Option<String>>>,
    /// Rows matched by the statement (`CLIENT_FOUND_ROWS`), for statements that return no rows.
    pub affected_rows: u64,
    pub last_insert_id: Option<u64>,
}

/// One slice of a streamed result. The first batch always carries the columns, even for an
/// empty result; later ones do not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Batch {
    pub columns: Option<Vec<Column>>,
    pub rows: Vec<Vec<Option<String>>>,
}

/// One statement's outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Rows {
        columns: Vec<Column>,
        rows: Vec<Vec<Option<String>>>,
        /// More rows existed than `max_rows`; the statement was stopped on the server.
        truncated: bool,
    },
    Done {
        affected_rows: u64,
        last_insert_id: Option<u64>,
    },
}

pub type BatchStream<'a> = Pin<Box<dyn Stream<Item = Result<Batch, MySqlError>> + Send + 'a>>;

fn row_text(columns: &[Column], mut row: Row) -> Vec<Option<String>> {
    (0..row.len())
        .map(|i| {
            let value = row.take_opt::<Value, _>(i).and_then(Result::ok)?;
            match columns.get(i) {
                Some(column) => value_to_text(column, value),
                None => value_to_text(&Column::plain(), value),
            }
        })
        .collect()
}

fn columns_of<P: Protocol>(result: &QueryResult<'_, '_, P>) -> Vec<Column> {
    result
        .columns_ref()
        .iter()
        .map(Column::from_driver)
        .collect()
}

impl Connection {
    /// Every result set of a (possibly multi-statement) text, fully read. For results that can be
    /// large use [`Connection::stream`] or [`Connection::run`] with a limit.
    pub async fn query(&mut self, sql: &str) -> Result<Vec<ResultSet>, MySqlError> {
        let mut result = self
            .conn
            .query_iter(sql)
            .await
            .map_err(MySqlError::from_driver)?;
        let mut sets = Vec::new();
        loop {
            let columns = columns_of(&result);
            // Read before `collect`, which moves on to the next result set's header.
            let affected_rows = result.affected_rows();
            let last_insert_id = result.last_insert_id();
            let rows: Vec<Row> = result.collect().await.map_err(MySqlError::from_driver)?;
            sets.push(ResultSet {
                rows: rows.into_iter().map(|r| row_text(&columns, r)).collect(),
                columns,
                affected_rows,
                last_insert_id,
            });
            if result.is_empty() {
                return Ok(sets);
            }
        }
    }

    /// `$n` markers rewritten to `?`, with the values in the order the server binds them.
    fn bind(&self, sql: &str, params: &[Option<String>]) -> Result<(String, Params), MySqlError> {
        let raw = self
            .info()
            .mysql
            .as_ref()
            .is_some_and(|m| m.no_backslash_escapes());
        let (positional, values) = saveslot_core::positionalize(sql, params, raw)
            .map_err(|e| MySqlError::Protocol(e.to_string()))?;
        if values.is_empty() {
            return Err(MySqlError::Protocol(
                "values were given but the statement has no $n placeholder".into(),
            ));
        }
        let values = values
            .into_iter()
            .map(|v| v.map_or(Value::NULL, |s| Value::Bytes(s.into_bytes())))
            .collect();
        Ok((positional, Params::Positional(values)))
    }

    /// Run `sql` (a `LOAD DATA LOCAL INFILE`), answering the server's request for the file with
    /// `data`; returns the rows it loaded. This handler serves this statement only, and there is
    /// no connection-wide one, so a server can never make SaveSlot read a file.
    pub(crate) async fn load_data(&mut self, sql: &str, data: Vec<u8>) -> Result<u64, MySqlError> {
        self.conn.set_infile_handler(async move {
            let chunk = Ok::<_, std::io::Error>(bytes::Bytes::from(data));
            let stream: InfileData = Box::pin(futures_util::stream::iter([chunk]));
            Ok(stream)
        });
        self.conn
            .query_drop(sql)
            .await
            .map_err(MySqlError::from_driver)?;
        Ok(self.conn.affected_rows())
    }

    /// One statement, with `params` bound to its `$1`, `$2`, … and at most `max_rows` rows kept.
    ///
    /// The limit is applied here, not by wrapping the statement: a derived table must have unique
    /// column names, so `SELECT a.id, b.id FROM …` would not survive the wrap. When more rows exist
    /// the session's own statement is killed (the server stops sending) and the rest is drained,
    /// so the connection is clean for the next statement.
    pub async fn run(
        &mut self,
        sql: &str,
        params: &[Option<String>],
        max_rows: Option<usize>,
    ) -> Result<Outcome, MySqlError> {
        let kill = self.kill_handle();
        if params.is_empty() {
            let result = self
                .conn
                .query_iter(sql)
                .await
                .map_err(MySqlError::from_driver)?;
            read_limited(result, max_rows, &kill).await
        } else {
            let (positional, values) = self.bind(sql, params)?;
            let result = self
                .conn
                .exec_iter(positional, values)
                .await
                .map_err(MySqlError::from_driver)?;
            read_limited(result, max_rows, &kill).await
        }
    }

    /// The first result set of `sql`, `batch_rows` rows at a time, so memory stays bounded however
    /// large the result is. Dropping the stream early leaves the rest unread; stop the statement
    /// with [`KillHandle::kill`] first when it is still running.
    pub async fn stream(
        &mut self,
        sql: &str,
        params: &[Option<String>],
        batch_rows: usize,
    ) -> Result<BatchStream<'_>, MySqlError> {
        let batch_rows = batch_rows.max(1);
        if params.is_empty() {
            let result = self
                .conn
                .query_iter(sql.to_owned())
                .await
                .map_err(MySqlError::from_driver)?;
            Ok(batches(result, batch_rows))
        } else {
            let (positional, values) = self.bind(sql, params)?;
            let result = self
                .conn
                .exec_iter(positional, values)
                .await
                .map_err(MySqlError::from_driver)?;
            Ok(batches(result, batch_rows))
        }
    }
}

async fn read_limited<P: Protocol>(
    mut result: QueryResult<'_, '_, P>,
    max_rows: Option<usize>,
    kill: &KillHandle,
) -> Result<Outcome, MySqlError> {
    let columns = columns_of(&result);
    if columns.is_empty() {
        let (affected_rows, last_insert_id) = (result.affected_rows(), result.last_insert_id());
        result
            .drop_result()
            .await
            .map_err(MySqlError::from_driver)?;
        return Ok(Outcome::Done {
            affected_rows,
            last_insert_id,
        });
    }
    let mut rows = Vec::new();
    let mut truncated = false;
    loop {
        match result.next().await {
            Ok(Some(row)) if max_rows.is_some_and(|m| rows.len() >= m) => {
                drop(row);
                truncated = true;
                break;
            }
            Ok(Some(row)) => rows.push(row_text(&columns, row)),
            Ok(None) => break,
            Err(e) => return Err(MySqlError::from_driver(e)),
        }
    }
    if truncated {
        // Stop the server first so the rows still on the wire are few. If the side connection
        // cannot be opened the drain below still ends the statement, only slower.
        let _ = kill.kill().await;
        while let Ok(Some(_)) = result.next().await {}
    }
    // Anything after the first result set (a multi-statement text) is read and dropped.
    result
        .drop_result()
        .await
        .or_else(|e| match MySqlError::from_driver(e) {
            MySqlError::Cancelled if truncated => Ok(()),
            other => Err(other),
        })?;
    Ok(Outcome::Rows {
        columns,
        rows,
        truncated,
    })
}

struct Rows<'a, P: Protocol> {
    result: QueryResult<'a, 'static, P>,
    columns: Vec<Column>,
    batch_rows: usize,
    first: bool,
}

enum StreamState<'a, P: Protocol> {
    Rows(Rows<'a, P>),
    /// An error found while finishing, delivered after the rows that preceded it.
    Failed(MySqlError),
    Done,
}

fn batches<'a, P: Protocol + Send + 'a>(
    result: QueryResult<'a, 'static, P>,
    batch_rows: usize,
) -> BatchStream<'a> {
    let columns = columns_of(&result);
    let start = StreamState::Rows(Rows {
        result,
        columns,
        batch_rows,
        first: true,
    });
    Box::pin(futures_util::stream::unfold(start, |state| async move {
        match state {
            StreamState::Rows(rows) => next_batch(rows).await,
            StreamState::Failed(e) => Some((Err(e), StreamState::Done)),
            StreamState::Done => None,
        }
    }))
}

async fn next_batch<'a, P: Protocol>(
    mut rows: Rows<'a, P>,
) -> Option<(Result<Batch, MySqlError>, StreamState<'a, P>)> {
    let mut out = Vec::with_capacity(rows.batch_rows.min(1024));
    let mut finished = false;
    while out.len() < rows.batch_rows {
        match rows.result.next().await {
            Ok(Some(row)) => out.push(row_text(&rows.columns, row)),
            Ok(None) => {
                finished = true;
                break;
            }
            Err(e) => return Some((Err(MySqlError::from_driver(e)), StreamState::Done)),
        }
    }
    let first = rows.first;
    if !finished {
        let columns = first.then(|| rows.columns.clone());
        rows.first = false;
        return Some((Ok(Batch { columns, rows: out }), StreamState::Rows(rows)));
    }
    // Read past anything after the first result set so the connection is clean for the next use.
    let after = match rows.result.drop_result().await {
        Ok(()) => StreamState::Done,
        Err(e) => StreamState::Failed(MySqlError::from_driver(e)),
    };
    if out.is_empty() && !first {
        return match after {
            StreamState::Failed(e) => Some((Err(e), StreamState::Done)),
            _ => None,
        };
    }
    Some((
        Ok(Batch {
            columns: first.then_some(rows.columns),
            rows: out,
        }),
        after,
    ))
}
