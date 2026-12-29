//! Loading rows on MySQL and MariaDB (16i), with the same promises as `saveslot-pg`'s loader
//! (ADR-049 §5): one transaction (unless `commit_every`), each batch under a savepoint and retried
//! row by row when the server refuses it, and a failed or abandoned load leaves nothing behind.
//!
//! Rows travel by `LOAD DATA LOCAL INFILE` when the server allows it, else by multi-row `INSERT`.
//! `LOCAL` turns bad values and duplicate keys into warnings, so a batch with any warning is
//! rolled back and inserted row by row, which names the bad rows.
//!
//! Two things differ from PostgreSQL. The session is made strict for the load, because a lax
//! `sql_mode` would store an adjusted value and only warn. And DDL commits by itself, so a table
//! the load created is dropped again, and a table it replaces is renamed aside first and put back.

use saveslot_core::load::{
    BatchReport, Creates, LoadPath, LoadSpec, LoadTarget, MAX_INSERT_ROWS, MAX_PARAMS, RowFailure,
    infile_rows, insert_sql, load_data_sql, load_path, truncate_sql,
};
use saveslot_core::{Cell, CoreError, DbError, Dialect};

use crate::connect::Connection;
use crate::error::MySqlError;
use crate::exec::Outcome;

/// Values sent with one `INSERT` stay below this, well inside every server's
/// `max_allowed_packet` (a packet over it ends the connection).
const STATEMENT_BYTES: usize = 4 * 1024 * 1024;
/// A converted value (`\x…` bytes, booleans) is bound up to this many times.
const BINDS_PER_VALUE: usize = 3;
/// The server rolled the whole transaction back: there is no savepoint to return to.
const ER_LOCK_DEADLOCK: u16 = 1213;
/// Table names are at most this many characters.
const NAME_CHARS: usize = 64;

/// How to take back what a load's setup did.
enum Undo {
    Drop(String),
    Restore { table: String, backup: String },
}

/// A running load.
pub struct Loading {
    dialect: &'static dyn Dialect,
    target: LoadTarget,
    finish_sql: Vec<String>,
    undo: Option<Undo>,
    /// The session's `sql_mode` before the load.
    sql_mode: String,
    /// Rows go by `LOAD DATA`.
    infile: bool,
    /// The target's engine can roll back; without that a batch is never tried twice.
    transactional: bool,
}

/// A statement's error, with whether the load can go on (the server refused it) or not.
fn server_error(e: MySqlError, sql: &str) -> Result<DbError, CoreError> {
    if e.code() == Some(ER_LOCK_DEADLOCK) {
        return Err(e.into_core_for(sql));
    }
    match e.into_core_for(sql) {
        CoreError::Db(db) => Ok(*db),
        other => Err(other),
    }
}

async fn run(conn: &mut Connection, sql: &str) -> Result<Outcome, CoreError> {
    conn.run(sql, &[], None)
        .await
        .map_err(|e| e.into_core_for(sql))
}

async fn names(
    conn: &mut Connection,
    sql: &str,
    params: &[Option<String>],
) -> Result<Vec<String>, CoreError> {
    let outcome = conn
        .run(sql, params, None)
        .await
        .map_err(|e| e.into_core_for(sql))?;
    Ok(match outcome {
        Outcome::Rows { rows, .. } => rows
            .into_iter()
            .filter_map(|mut r| if r.is_empty() { None } else { r.swap_remove(0) })
            .collect(),
        Outcome::Done { .. } => Vec::new(),
    })
}

impl Loading {
    /// Make the session strict, run the setup and open the transaction. On an error nothing has
    /// changed.
    pub async fn start(conn: &mut Connection, spec: &LoadSpec) -> Result<Self, CoreError> {
        if !spec.setup_sql.is_empty() && spec.creates.is_none() {
            return Err(CoreError::Invalid(
                "MySQL and MariaDB commit table changes at once, so this load's setup could not \
                 be undone"
                    .into(),
            ));
        }
        let sql_mode = names(conn, "SELECT @@SESSION.sql_mode", &[])
            .await?
            .pop()
            .unwrap_or_default();
        run(
            conn,
            "SET SESSION sql_mode = CONCAT_WS(',', NULLIF(@@SESSION.sql_mode, ''), \
             'STRICT_ALL_TABLES')",
        )
        .await?;
        let mut loading = Loading {
            dialect: conn.info().dialect(),
            target: spec.target.clone(),
            finish_sql: spec.finish_sql.clone(),
            undo: None,
            sql_mode,
            infile: load_path(conn.info().capabilities, spec.target.columns.len())
                == LoadPath::LocalInfile,
            transactional: true,
        };
        match loading.set_up(conn, spec).await {
            Ok(()) => Ok(loading),
            Err(e) => {
                loading.abort(conn).await;
                Err(e)
            }
        }
    }

    async fn set_up(&mut self, conn: &mut Connection, spec: &LoadSpec) -> Result<(), CoreError> {
        let mut undo = match spec.creates {
            Some(creates) => self.prepare_table(conn, creates).await?,
            None => None,
        };
        // A table that was renamed aside must come back even if the first statement fails; a new
        // one is only ours to drop once it exists.
        if matches!(undo, Some(Undo::Restore { .. })) {
            self.undo = undo.take();
        }
        for sql in &spec.setup_sql {
            run(conn, sql).await?;
        }
        if undo.is_some() {
            self.undo = undo;
        }
        let params = [self.target.schema.clone(), Some(self.target.table.clone())];
        let transactions = names(
            conn,
            "SELECT e.transactions FROM information_schema.tables t \
             JOIN information_schema.engines e ON e.engine = t.engine \
             WHERE t.table_schema = COALESCE($1, DATABASE()) AND t.table_name = $2",
            &params,
        )
        .await?;
        self.transactional = transactions.first().is_none_or(|t| t != "NO");
        if spec.truncate && !self.transactional {
            return Err(CoreError::Invalid(format!(
                "{} is stored by an engine that cannot roll back, so emptying it cannot be \
                 undone if the load fails; empty it yourself first",
                self.target.table
            )));
        }
        self.begin(conn).await?;
        if spec.truncate {
            let sql = truncate_sql(self.dialect, &self.target)?;
            run(conn, &sql).await?;
        }
        Ok(())
    }

    /// A table that cannot roll back gets no transaction: it would undo nothing, and a server that
    /// keeps GTIDs consistent refuses the second write to such a table inside one.
    async fn begin(&self, conn: &mut Connection) -> Result<(), CoreError> {
        if self.transactional {
            run(conn, "START TRANSACTION").await?;
        }
        Ok(())
    }

    /// What undoes creating the target; a replaced table is renamed out of the way.
    async fn prepare_table(
        &mut self,
        conn: &mut Connection,
        creates: Creates,
    ) -> Result<Option<Undo>, CoreError> {
        let table = self.target.qualified(self.dialect)?;
        let params = [self.target.schema.clone(), Some(self.target.table.clone())];
        let exists = names(
            conn,
            "SELECT table_name FROM information_schema.tables \
             WHERE table_schema = COALESCE($1, DATABASE()) AND table_name = $2",
            &params,
        )
        .await?;
        if exists.is_empty() {
            return Ok(Some(Undo::Drop(table)));
        }
        if creates == Creates::NewTable {
            // The `CREATE TABLE` fails on its own, and the table is not ours to drop.
            return Ok(None);
        }
        let referencing = names(
            conn,
            "SELECT DISTINCT table_name FROM information_schema.key_column_usage \
             WHERE referenced_table_schema = COALESCE($1, DATABASE()) \
             AND referenced_table_name = $2 \
             AND NOT (table_schema = COALESCE($1, DATABASE()) AND table_name = $2)",
            &params,
        )
        .await?;
        if !referencing.is_empty() {
            return Err(CoreError::Invalid(format!(
                "{} cannot be replaced: {} references it",
                self.target.table,
                referencing.join(", ")
            )));
        }
        let suffix = format!("_saveslot_old_{}", conn.connection_id());
        let stem: String = self
            .target
            .table
            .chars()
            .take(NAME_CHARS.saturating_sub(suffix.len()))
            .collect();
        let mut aside = self.target.clone();
        aside.table = format!("{stem}{suffix}");
        let backup = aside.qualified(self.dialect)?;
        run(conn, &format!("RENAME TABLE {table} TO {backup}")).await?;
        Ok(Some(Undo::Restore { table, backup }))
    }

    /// One batch under a savepoint. `Err`: the load cannot go on.
    pub async fn batch(
        &mut self,
        conn: &mut Connection,
        rows: &[Vec<Cell>],
        stop_at_first: bool,
    ) -> Result<BatchReport, CoreError> {
        let width = self.target.columns.len();
        if let Some((i, r)) = rows.iter().enumerate().find(|(_, r)| r.len() != width) {
            return Err(CoreError::Invalid(format!(
                "row {} has {} values for {width} columns",
                i + 1,
                r.len()
            )));
        }
        if rows.is_empty() {
            return Ok(BatchReport::default());
        }
        if !self.transactional {
            return self.one_by_one(conn, rows, stop_at_first).await;
        }
        run(conn, "SAVEPOINT saveslot_batch").await?;
        let clean = match self.send(conn, rows).await {
            Ok(clean) => clean,
            Err(e) => {
                server_error(e, "INSERT")?;
                false
            }
        };
        if clean {
            run(conn, "RELEASE SAVEPOINT saveslot_batch").await?;
            return Ok(BatchReport {
                loaded: rows.len() as u64,
                failed: Vec::new(),
            });
        }
        run(conn, "ROLLBACK TO SAVEPOINT saveslot_batch").await?;
        // Find the bad rows one by one; the good ones load.
        let report = self.one_by_one(conn, rows, stop_at_first).await?;
        run(conn, "RELEASE SAVEPOINT saveslot_batch").await?;
        Ok(report)
    }

    /// Every row in its own `INSERT`; a refused one is undone by the server (and, where the engine
    /// can roll back, by the savepoint).
    async fn one_by_one(
        &self,
        conn: &mut Connection,
        rows: &[Vec<Cell>],
        stop_at_first: bool,
    ) -> Result<BatchReport, CoreError> {
        let mut report = BatchReport::default();
        for (index, row) in rows.iter().enumerate() {
            if self.transactional {
                run(conn, "SAVEPOINT saveslot_row").await?;
            }
            match self.insert(conn, std::slice::from_ref(row)).await {
                Ok(()) => {
                    if self.transactional {
                        run(conn, "RELEASE SAVEPOINT saveslot_row").await?;
                    }
                    report.loaded += 1;
                }
                Err(e) => {
                    let error = server_error(e, "INSERT")?;
                    if self.transactional {
                        run(conn, "ROLLBACK TO SAVEPOINT saveslot_row").await?;
                    }
                    report.failed.push(RowFailure { index, error });
                    if stop_at_first {
                        break;
                    }
                }
            }
        }
        Ok(report)
    }

    /// The whole batch at once. `false`: it went in with a warning or short of rows.
    async fn send(&self, conn: &mut Connection, rows: &[Vec<Cell>]) -> Result<bool, MySqlError> {
        if !self.infile {
            for chunk in chunks(rows, self.target.columns.len()) {
                self.insert(conn, chunk).await?;
            }
            return Ok(true);
        }
        let sql = load_data_sql(self.dialect, &self.target)
            .map_err(|e| MySqlError::Protocol(e.to_string()))?;
        let mut data = Vec::new();
        infile_rows(rows, &mut data);
        let loaded = conn.load_data(&sql, data).await?;
        let warnings = conn.run("SELECT @@warning_count", &[], None).await?;
        let quiet = matches!(
            &warnings,
            Outcome::Rows { rows, .. }
                if rows.first().and_then(|r| r.first()).and_then(Option::as_deref) == Some("0")
        );
        Ok(quiet && loaded == rows.len() as u64)
    }

    async fn insert(&self, conn: &mut Connection, rows: &[Vec<Cell>]) -> Result<(), MySqlError> {
        let sql = insert_sql(self.dialect, &self.target, rows.len())
            .map_err(|e| MySqlError::Protocol(e.to_string()))?;
        let values: Vec<Option<String>> = rows
            .iter()
            .flatten()
            .map(|c| c.as_str().map(str::to_owned))
            .collect();
        conn.run(&sql, &values, None).await.map(drop)
    }

    /// Keep what has loaded so far (`commit_every`) and go on. A table this load created or
    /// replaced stays from here on, as it does on PostgreSQL once it is committed.
    pub async fn commit_part(&mut self, conn: &mut Connection) -> Result<(), CoreError> {
        run(conn, "COMMIT").await?;
        self.keep(conn).await?;
        self.begin(conn).await
    }

    /// Run what comes after the last row and commit.
    pub async fn finish(mut self, conn: &mut Connection) -> Result<(), CoreError> {
        for sql in std::mem::take(&mut self.finish_sql) {
            if let Err(e) = run(conn, &sql).await {
                self.abort(conn).await;
                return Err(e);
            }
        }
        match conn.run("COMMIT", &[], None).await {
            Ok(_) => {}
            // Whether it was applied is unknown: undoing the table now could destroy the rows.
            Err(e @ (MySqlError::Lost(_) | MySqlError::Cancelled)) => {
                return Err(e.into_core_for("COMMIT"));
            }
            Err(e) => {
                let e = e.into_core_for("COMMIT");
                self.abort(conn).await;
                return Err(e);
            }
        }
        let kept = self.keep(conn).await;
        self.restore_mode(conn).await;
        kept
    }

    /// Make the created or replaced table permanent.
    async fn keep(&mut self, conn: &mut Connection) -> Result<(), CoreError> {
        if let Some(Undo::Restore { backup, .. }) = self.undo.take() {
            let sql = format!("DROP TABLE {backup}");
            run(conn, &sql).await.map_err(|e| {
                CoreError::Invalid(format!(
                    "the rows were loaded, but the old table {backup} could not be dropped: {e}"
                ))
            })?;
        }
        Ok(())
    }

    /// Roll back what was not committed and take the setup back. Errors are not reported: the
    /// caller already has the one that matters, and a lost connection leaves the old table under
    /// its `_saveslot_old_` name.
    pub async fn abort(mut self, conn: &mut Connection) {
        let _ = conn.run("ROLLBACK", &[], None).await;
        match self.undo.take() {
            Some(Undo::Drop(table)) => {
                let _ = conn
                    .run(&format!("DROP TABLE IF EXISTS {table}"), &[], None)
                    .await;
            }
            Some(Undo::Restore { table, backup }) => {
                let _ = conn
                    .run(&format!("DROP TABLE IF EXISTS {table}"), &[], None)
                    .await;
                let _ = conn
                    .run(&format!("RENAME TABLE {backup} TO {table}"), &[], None)
                    .await;
            }
            None => {}
        }
        self.restore_mode(conn).await;
    }

    async fn restore_mode(&self, conn: &mut Connection) {
        let mode = [Some(self.sql_mode.clone())];
        let _ = conn.run("SET SESSION sql_mode = $1", &mode, None).await;
    }
}

/// The rows of each `INSERT`: within the parameter count and the statement size.
fn chunks(rows: &[Vec<Cell>], width: usize) -> impl Iterator<Item = &[Vec<Cell>]> {
    let most = (MAX_PARAMS / (width.max(1) * BINDS_PER_VALUE)).clamp(1, MAX_INSERT_ROWS);
    let mut rest = rows;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let mut bytes = 0;
        let fit = rest
            .iter()
            .take(most)
            .take_while(|row| {
                bytes += row
                    .iter()
                    .map(|c| c.as_str().map_or(1, str::len) * BINDS_PER_VALUE)
                    .sum::<usize>();
                bytes <= STATEMENT_BYTES
            })
            .count()
            // One row over the limit still goes by itself, and the server says what is wrong.
            .max(1);
        let (chunk, after) = rest.split_at(fit.min(rest.len()));
        rest = after;
        Some(chunk)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(n: usize, bytes: usize) -> Vec<Vec<Cell>> {
        (0..n)
            .map(|_| vec![Cell::text("x".repeat(bytes))])
            .collect()
    }

    #[test]
    fn chunks_stay_within_the_row_and_byte_limits_and_keep_every_row() {
        let small = rows(2_500, 1);
        let sizes: Vec<usize> = chunks(&small, 1).map(<[_]>::len).collect();
        assert_eq!(sizes, [1_000, 1_000, 500]);
        // 1 MiB values, each bound up to three times: one to a statement.
        let big = rows(3, 1024 * 1024);
        let sizes: Vec<usize> = chunks(&big, 1).map(<[_]>::len).collect();
        assert_eq!(sizes, [1, 1, 1]);
        // A row larger than the limit is still sent.
        let huge = rows(1, STATEMENT_BYTES);
        assert_eq!(chunks(&huge, 1).count(), 1);
    }
}
