//! Running one statement and handing over every value as text (ADR-003, ADR-109 §6). DuckDB is
//! asked for the text wherever a statement can be wrapped to ask it.

use duckdb::arrow::record_batch::RecordBatch;
use duckdb::core::LogicalTypeId;
use duckdb::{Connection, params_from_iter};
use saveslot_core::duckdb::{DuckDbDialect, Shape, Statement};
use saveslot_core::sql::command_tag;
use saveslot_core::{Cell, ColumnMeta, DbError, Dialect as _};

use crate::config::error;
use crate::written;

/// What a statement gives back, handed over as it arrives.
pub(crate) enum Part {
    /// Once, before any row.
    Columns(Vec<ColumnMeta>),
    Row(Vec<Cell>),
}

/// Takes the parts; `false` asks for no more rows.
pub(crate) type Out<'a> = dyn FnMut(Part) -> bool + 'a;

/// How a statement ended.
pub(crate) enum Done {
    Rows,
    Command { tag: String, rows_affected: u64 },
}

/// Runs `statement`, the only one of `sql`, with `binds` as `$1`, `$2`, …
#[allow(clippy::result_large_err)]
pub(crate) fn run(
    conn: &Connection,
    sql: &str,
    statement: &Statement,
    binds: &[Option<String>],
    out: &mut Out<'_>,
) -> Result<Done, DbError> {
    let text = Text { conn, sql, binds };
    // Up to the statement's end, so that a position in it is one in `sql`: the semicolon and what
    // follows are left out.
    let body = sql.get(..statement.range.end).unwrap_or(sql);
    match statement.shape() {
        Shape::Query => text.query(body, out),
        Shape::Change { returning: true } => text.returning(body, out),
        Shape::Change { returning: false } => text.command(body, statement.verb(), true),
        Shape::Rows => text.rows(body, out),
        Shape::Command => text.command(body, body, statement.verb() == "COPY"),
    }
}

pub(crate) struct Text<'a> {
    pub(crate) conn: &'a Connection,
    /// The text that errors point into.
    pub(crate) sql: &'a str,
    pub(crate) binds: &'a [Option<String>],
}

impl Text<'_> {
    /// DuckDB's error for a statement that starts `prefix` bytes into what was run.
    fn failed(&self, e: &duckdb::Error, prefix: usize) -> DbError {
        duck_error(e, self.sql, prefix)
    }

    #[allow(clippy::result_large_err)]
    fn prepare(&self, run: &str, prefix: usize) -> Result<duckdb::Statement<'_>, DbError> {
        self.conn.prepare(run).map_err(|e| self.failed(&e, prefix))
    }

    /// The value of each of the statement's placeholders, in DuckDB's order.
    fn values(&self, prepared: &duckdb::Statement<'_>) -> Vec<Option<&str>> {
        (1..=prepared.parameter_count())
            .map(|at| {
                let number = prepared.parameter_name(at).ok();
                let number = number.and_then(|name| name.parse().ok()).unwrap_or(at);
                let value = number.checked_sub(1).and_then(|at| self.binds.get(at));
                value.and_then(Option::as_deref)
            })
            .collect()
    }

    /// Reads a result that is all text, batch by batch as DuckDB makes it, until `each` says
    /// enough.
    #[allow(clippy::result_large_err)]
    fn stream(
        &self,
        run: &str,
        prefix: usize,
        mut each: impl FnMut(&[Vec<Cell>]) -> bool,
    ) -> Result<(), DbError> {
        let mut prepared = self.prepare(run, prefix)?;
        let values = self.values(&prepared);
        let batches = prepared
            .stream_arrow(params_from_iter(values))
            .map_err(|e| self.failed(&e, prefix))?;
        for batch in batches {
            let batch = batch.map_err(|e| self.failed(&e, prefix))?;
            if !each(&columns_of(self.conn, &batch)?) {
                break;
            }
        }
        Ok(())
    }

    /// Reads a whole result at once: what changes data has then changed all of it.
    #[allow(clippy::result_large_err)]
    pub(crate) fn all(
        &self,
        run: &str,
        prefix: usize,
    ) -> Result<(Vec<String>, Vec<Vec<Cell>>), DbError> {
        let mut prepared = self.prepare(run, prefix)?;
        let values = self.values(&prepared);
        let batches = prepared
            .query_arrow(params_from_iter(values))
            .map_err(|e| self.failed(&e, prefix))?;
        let schema = batches.get_schema();
        let names = schema.fields().iter().map(|f| f.name().clone()).collect();
        let mut columns = vec![Vec::new(); schema.fields().len()];
        for batch in batches {
            for (column, cells) in columns.iter_mut().zip(columns_of(self.conn, &batch)?) {
                column.extend(cells);
            }
        }
        Ok((names, columns))
    }

    /// `DESCRIBE` names the columns and their types without running anything; the statement is
    /// then asked for every column as text, by position, which keeps equal names apart.
    #[allow(clippy::result_large_err)]
    fn query(&self, body: &str, out: &mut Out<'_>) -> Result<Done, DbError> {
        const DESCRIBE: &str = "DESCRIBE ";
        let mut columns = Vec::new();
        self.stream(&format!("{DESCRIBE}{body}"), DESCRIBE.len(), |read| {
            if let [names, types, ..] = read {
                for (name, type_name) in names.iter().zip(types) {
                    let name = name.as_str().unwrap_or_default().to_owned();
                    columns.push(column(name, type_name.as_str().map(str::to_owned)));
                }
            }
            true
        })?;
        let asked: Vec<String> = columns
            .iter()
            .enumerate()
            .map(|(at, column)| {
                let type_name = column.type_name.as_deref().unwrap_or_default();
                DuckDbDialect.select_expr(&format!("#{}", at + 1), type_name)
            })
            .collect();
        let head = format!("SELECT {} FROM (\n", asked.join(", "));
        if !out(Part::Columns(columns)) {
            return Ok(Done::Rows);
        }
        self.stream(&format!("{head}{body}\n)"), head.len(), |read| {
            send(read, out)
        })?;
        Ok(Done::Rows)
    }

    /// A change that returns rows runs as a named query, which alone DuckDB lets change data.
    /// Each column is asked for as text, its type by name, and a `BLOB` once more as hex.
    #[allow(clippy::result_large_err)]
    fn returning(&self, body: &str, out: &mut Out<'_>) -> Result<Done, DbError> {
        const HEAD: &str = "WITH saveslot_r AS (\n";
        // Preparing it runs nothing, and tells how many columns come back.
        let (count, blobs) = {
            let prepared = self.prepare(body, 0)?;
            let count = prepared.column_count();
            let blobs: Vec<usize> = (1..=count)
                .filter(|at| prepared.column_logical_type(at - 1).id() == LogicalTypeId::Blob)
                .collect();
            (count, blobs)
        };
        let mut asked = vec!["COLUMNS(*)::VARCHAR".to_owned()];
        asked.extend((1..=count).map(|at| format!("typeof(#{at})")));
        asked.extend(
            blobs
                .iter()
                .map(|at| DuckDbDialect.select_expr(&format!("#{at}"), "BLOB")),
        );
        let run = format!(
            "{HEAD}{body}\n) SELECT {} FROM saveslot_r",
            asked.join(", ")
        );
        let (names, mut read) = self.all(&run, HEAD.len())?;
        let hex = read.split_off((2 * count).min(read.len()));
        let types = read.split_off(count.min(read.len()));
        for (at, cells) in blobs.iter().zip(hex) {
            if let Some(column) = read.get_mut(at - 1) {
                *column = cells;
            }
        }
        let columns = names
            .into_iter()
            .take(count)
            .enumerate()
            .map(|(at, name)| {
                // With no rows there is nothing to type.
                let type_name = types.get(at).and_then(|t| t.first()).and_then(Cell::as_str);
                column(name, type_name.map(str::to_owned))
            })
            .collect();
        if out(Part::Columns(columns)) {
            send(&read, out);
        }
        Ok(Done::Rows)
    }

    /// `EXPLAIN`, `CALL`, `PRAGMA` and `EXECUTE` cannot be wrapped, so their values are written
    /// here. Those that cannot be written as DuckDB would are refused before anything runs.
    #[allow(clippy::result_large_err)]
    fn rows(&self, body: &str, out: &mut Out<'_>) -> Result<Done, DbError> {
        let mut prepared = self.prepare(body, 0)?;
        let types: Vec<LogicalTypeId> = (0..prepared.column_count())
            .map(|at| prepared.column_logical_type(at).id())
            .collect();
        if !types.iter().all(|id| written::can_write(*id)) {
            return Err(error(
                "0A000",
                "SaveSlot cannot show one of these columns as it is. Cast the column to VARCHAR \
                 to see it here.",
            ));
        }
        let values = self.values(&prepared);
        let batches = prepared
            .query_arrow(params_from_iter(values))
            .map_err(|e| self.failed(&e, 0))?;
        let schema = batches.get_schema();
        let columns: Vec<ColumnMeta> = schema
            .fields()
            .iter()
            .zip(&types)
            .map(|(field, id)| column(field.name().clone(), Some(written::type_name(*id))))
            .collect();
        let mut rows = Vec::new();
        // All of them first: writing a float asks the connection.
        for batch in batches.collect::<Vec<_>>() {
            let read = columns_of(self.conn, &batch)?;
            rows.extend((0..batch.num_rows()).map(|at| row_of(&read, at)));
        }
        // What returns nothing says `Success`, as a `PRAGMA` that sets something does.
        if rows.is_empty() && matches!(columns.as_slice(), [only] if only.name == "Success") {
            return Ok(command(command_tag(body, 0), 0));
        }
        if out(Part::Columns(columns)) {
            for row in rows {
                if !out(Part::Row(row)) {
                    break;
                }
            }
        }
        Ok(Done::Rows)
    }

    /// Runs a statement without rows, and says how many it changed.
    #[allow(clippy::result_large_err)]
    pub(crate) fn changed(&self, run: &str) -> Result<u64, DbError> {
        let mut prepared = self.prepare(run, 0)?;
        let values = self.values(&prepared);
        let changed = prepared
            .execute(params_from_iter(values))
            .map_err(|e| self.failed(&e, 0))?;
        Ok(u64::try_from(changed).unwrap_or_default())
    }

    /// A statement without rows. `tag_from` starts with the word the tag is made of.
    #[allow(clippy::result_large_err)]
    fn command(&self, body: &str, tag_from: &str, counts: bool) -> Result<Done, DbError> {
        let affected = if counts || !self.binds.is_empty() {
            self.changed(body)?
        } else {
            // Unprepared: a pragma that stands for several statements is prepared by running all
            // but the last.
            self.conn
                .execute_batch(body)
                .map_err(|e| self.failed(&e, 0))?;
            0
        };
        let affected = if counts { affected } else { 0 };
        Ok(command(command_tag(tag_from, affected), affected))
    }
}

fn command(tag: String, rows_affected: u64) -> Done {
    Done::Command { tag, rows_affected }
}

pub(crate) fn duck_error(e: &duckdb::Error, sql: &str, prefix: usize) -> DbError {
    let said = match e {
        duckdb::Error::DuckDBFailure(_, Some(said)) => said.clone(),
        other => other.to_string(),
    };
    saveslot_core::duckdb::db_error(&said, sql, prefix)
}

fn column(name: String, type_name: Option<String>) -> ColumnMeta {
    ColumnMeta {
        name,
        type_oid: 0,
        type_name,
        origin: None,
    }
}

/// Hands over the rows of `columns` until no more are wanted.
fn send(columns: &[Vec<Cell>], out: &mut Out<'_>) -> bool {
    let count = columns.first().map_or(0, Vec::len);
    (0..count).all(|at| out(Part::Row(row_of(columns, at))))
}

fn row_of(columns: &[Vec<Cell>], at: usize) -> Vec<Cell> {
    columns
        .iter()
        .map(|column| column.get(at).cloned().unwrap_or(Cell::Null))
        .collect()
}

#[allow(clippy::result_large_err)]
fn columns_of(conn: &Connection, batch: &RecordBatch) -> Result<Vec<Vec<Cell>>, DbError> {
    batch
        .columns()
        .iter()
        .map(|array| written::cells(conn, array.as_ref()))
        .collect::<Result<_, _>>()
        .map_err(|e| {
            error(
                "22008",
                &format!("could not read a value: {e}. Cast the column to VARCHAR to see it here."),
            )
        })
}
