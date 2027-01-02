//! Loading rows (ADR-109). Each batch is appended as text to a temporary table and cast by DuckDB
//! as it is inserted, with the cast an edit uses: the appender alone cannot cast into every type.
//! There are no savepoints, so a load is all or nothing and the first refused row ends it.

use duckdb::{Connection, appender_params_from_iter};
use saveslot_core::duckdb::{NEW_NUMBER_TYPE, cast_text, rounds_new_number};
use saveslot_core::load::{BatchReport, LoadSpec, LoadTarget, RowFailure, truncate_sql};
use saveslot_core::{Cell, CoreError, EngineKind, TxStatus, dialect_for};

use crate::Engine;
use crate::config::error;
use crate::engine::permitted;
use crate::gate::{self, GATE};
use crate::text::duck_error;
use crate::tx;

/// Where a batch waits to be cast. Its columns are `c0`, `c1`, …, all text.
const STAGE: &str = "temp.main.saveslot_load_rows";

const ROLLED_BACK: &str = "the load was rolled back, so nothing was loaded";

impl Engine {
    /// Open the load's transaction, create and empty the table as asked.
    pub fn load_begin(&mut self, spec: &LoadSpec) -> Result<(), CoreError> {
        if self.info().read_only {
            return Err(CoreError::Invalid(
                "this connection is read-only, so nothing can be loaded".into(),
            ));
        }
        if self.tx_status() != TxStatus::Idle {
            return Err(CoreError::Invalid(
                "a transaction is already open on this session".into(),
            ));
        }
        let mut setup = spec.setup_sql.clone();
        if spec.truncate {
            setup.push(truncate_sql(dialect_for(EngineKind::DuckDb), &spec.target)?);
        }
        run(self.connection(), "BEGIN")?;
        let begun = setup
            .iter()
            .try_for_each(|sql| self.checked(sql))
            .and_then(|()| self.not_null_columns(&spec.target));
        match begun {
            Ok(required) => {
                self.load_required = required;
                self.load_creates = spec.creates.is_some();
                Ok(())
            }
            Err(e) => {
                self.load_abort();
                Err(e)
            }
        }
    }

    /// Insert `rows`. A row DuckDB refuses rolls the whole load back and is reported.
    pub fn load_rows(
        &mut self,
        target: &LoadTarget,
        rows: &[Vec<Cell>],
        stop_at_first: bool,
    ) -> Result<BatchReport, CoreError> {
        if !stop_at_first {
            return Err(CoreError::Invalid(
                "DuckDB has no savepoints, so a row it refuses cannot be skipped. Choose \
                 “Stop and load nothing”"
                    .into(),
            ));
        }
        if self.tx_status() != TxStatus::InTransaction {
            return Err(CoreError::Invalid(ROLLED_BACK.into()));
        }
        let width = target.columns.len();
        if let Some((i, row)) = rows.iter().enumerate().find(|(_, r)| r.len() != width) {
            return Err(CoreError::Invalid(format!(
                "row {} has {} values for {width} columns",
                i + 1,
                row.len()
            )));
        }
        let mut report = BatchReport::default();
        if rows.is_empty() {
            return Ok(report);
        }
        if self.load_creates
            && let Some(failed) = rounded_row(target, rows)
        {
            tx::rollback(self.connection());
            report.failed.push(failed);
            return Ok(report);
        }
        let d = dialect_for(EngineKind::DuckDb);
        let names: Result<Vec<String>, CoreError> = target
            .columns
            .iter()
            .map(|c| d.quote_ident(&c.name))
            .collect();
        let values: Vec<String> = target
            .columns
            .iter()
            .enumerate()
            .map(|(i, c)| cast_text(&format!("c{i}"), &c.type_name))
            .collect();
        let insert = format!(
            "INSERT INTO {} ({}) SELECT {} FROM {STAGE}",
            target.qualified(d)?,
            names?.join(", "),
            values.join(", ")
        );
        match self.stage(width, rows).and_then(|()| self.checked(&insert)) {
            Ok(()) => report.loaded = rows.len() as u64,
            Err(e) => {
                tx::rollback(self.connection());
                let Some(failed) = self.refused_row(target, rows) else {
                    return Err(e);
                };
                report.failed.push(failed);
            }
        }
        Ok(report)
    }

    /// `COMMIT` and open the next transaction (`commit_every`).
    pub fn load_commit_and_continue(&mut self) -> Result<(), CoreError> {
        self.commit_load()?;
        run(self.connection(), "BEGIN")
    }

    pub fn load_finish(&mut self, finish_sql: &[String]) -> Result<(), CoreError> {
        // DuckDB reports a `COMMIT` with nothing to commit as a success.
        if self.tx_status() != TxStatus::InTransaction {
            self.load_abort();
            return Err(CoreError::Invalid(ROLLED_BACK.into()));
        }
        let finished = finish_sql
            .iter()
            .try_for_each(|sql| self.checked(sql))
            .and_then(|()| run(self.connection(), &format!("DROP TABLE IF EXISTS {STAGE}")))
            .and_then(|()| self.commit_load());
        if finished.is_err() {
            self.load_abort();
        }
        finished
    }

    pub fn load_abort(&mut self) {
        let conn = self.connection();
        tx::rollback(conn);
        // `commit_every` may have committed it into the session.
        let _ = conn.execute_batch(&format!("DROP TABLE IF EXISTS {STAGE}"));
    }

    /// A statement of the load, held to what a typed one is: setup and finish statements can be
    /// the user's own text, and so can a new column's type.
    fn checked(&self, sql: &str) -> Result<(), CoreError> {
        let conn = self.connection();
        permitted(conn, sql, &[])?;
        run(conn, sql)
    }

    /// Commits can only happen while no edit is being applied.
    fn commit_load(&mut self) -> Result<(), CoreError> {
        let Some(_pass) = GATE.commit(gate::WAIT) else {
            return Err(error(
                "55P03",
                "An edit is being applied to a DuckDB database. Run the load again when it has \
                 finished.",
            )
            .into());
        };
        run(self.connection(), "COMMIT")
    }

    /// Replace the staging table with `rows`.
    fn stage(&self, width: usize, rows: &[Vec<Cell>]) -> Result<(), CoreError> {
        let conn = self.connection();
        let columns: Vec<String> = (0..width).map(|i| format!("c{i} VARCHAR")).collect();
        let create = format!(
            "CREATE OR REPLACE TEMP TABLE {STAGE} ({})",
            columns.join(", ")
        );
        run(conn, &create)?;
        let append = || -> duckdb::Result<()> {
            let mut appender =
                conn.appender_to_catalog_and_db("saveslot_load_rows", "temp", "main")?;
            for row in rows {
                appender.append_row(appender_params_from_iter(row.iter().map(Cell::as_str)))?;
            }
            appender.flush()
        };
        append().map_err(|e| duck_error(&e, "", 0).into())
    }

    /// The columns of the target that refuse NULL, in lower case.
    fn not_null_columns(&self, target: &LoadTarget) -> Result<Vec<String>, CoreError> {
        let query = || -> duckdb::Result<Vec<String>> {
            let mut statement = self.connection().prepare(
                "SELECT lower(column_name) FROM duckdb_columns() \
                 WHERE database_name = current_database() \
                 AND lower(schema_name) = lower(coalesce(?, current_schema())) \
                 AND lower(table_name) = lower(?) AND NOT is_nullable",
            )?;
            let names = statement
                .query_map(duckdb::params![target.schema, target.table], |row| {
                    row.get(0)
                })?;
            names.collect()
        };
        query().map_err(|e| duck_error(&e, "", 0).into())
    }

    /// The first row of `rows` with a value its column does not take, and why. `None` when each
    /// value is fine on its own, as when a key is already there.
    fn refused_row(&mut self, target: &LoadTarget, rows: &[Vec<Cell>]) -> Option<RowFailure> {
        let refuses: Vec<String> = target
            .columns
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let cast = cast_text(&format!("c{i}"), &c.type_name);
                if self.load_required.contains(&c.name.to_lowercase()) {
                    format!("TRY({cast}) IS NULL")
                } else {
                    format!("c{i} IS NOT NULL AND TRY({cast}) IS NULL")
                }
            })
            .collect();
        let cases: Vec<String> = refuses
            .iter()
            .enumerate()
            .map(|(i, refused)| format!("WHEN {refused} THEN {i}"))
            .collect();
        let find = format!(
            // Row ids follow the order of the batch, but do not start at 0 in a transaction.
            "SELECT rowid - (SELECT min(rowid) FROM {STAGE}), CASE {} END AS bad FROM {STAGE} \
             WHERE ({}) ORDER BY rowid LIMIT 1",
            cases.join(" "),
            refuses.join(") OR (")
        );
        run(self.connection(), "BEGIN").ok()?;
        let found = self.stage(target.columns.len(), rows).ok().and_then(|()| {
            self.connection()
                .query_row(&find, [], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
                })
                .ok()
        });
        tx::rollback(self.connection());
        let (row, column) = found?;
        let (index, column) = (usize::try_from(row).ok()?, usize::try_from(column).ok()?);
        let name = &target.columns.get(column)?.name;
        let type_name = &target.columns.get(column)?.type_name;
        let error = match rows.get(index)?.get(column)?.as_str() {
            None => error("23502", &format!("column \"{name}\": NULL is not allowed")),
            Some(value) => {
                let sql = format!("SELECT {}", cast_text("$1", type_name));
                let Err(CoreError::Db(mut e)) = self.query_params(&sql, &[value.to_owned()]) else {
                    return None;
                };
                e.message = format!("column \"{name}\": {}", e.message);
                *e
            }
        };
        Some(RowFailure { index, error })
    }
}

/// The first value that a number column SaveSlot is creating would round. The type was guessed
/// from the first rows, so a later one may not fit it.
fn rounded_row(target: &LoadTarget, rows: &[Vec<Cell>]) -> Option<RowFailure> {
    let numbers: Vec<(usize, &str)> = target
        .columns
        .iter()
        .enumerate()
        .filter(|(_, c)| c.type_name.trim().eq_ignore_ascii_case(NEW_NUMBER_TYPE))
        .map(|(i, c)| (i, c.name.as_str()))
        .collect();
    rows.iter().enumerate().find_map(|(index, row)| {
        numbers.iter().find_map(|(i, name)| {
            let value = row.get(*i)?.as_str()?;
            rounds_new_number(value).then(|| RowFailure {
                index,
                error: error(
                    "22003",
                    &format!(
                        "column \"{name}\": {NEW_NUMBER_TYPE} would round {value}. Give the \
                         column another type, such as DOUBLE or VARCHAR."
                    ),
                ),
            })
        })
    })
}

/// Runs a statement for what it does.
fn run(conn: &Connection, sql: &str) -> Result<(), CoreError> {
    conn.execute_batch(sql)
        .map_err(|e| duck_error(&e, sql, 0).into())
}
