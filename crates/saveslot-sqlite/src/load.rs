//! Loading rows (Phase 13e, ADR-049 §4): one prepared single-row `INSERT`, reused for every row
//! inside `BEGIN IMMEDIATE`, is SQLite's fastest path. A row SQLite refuses undoes only its own
//! statement, so bad rows are skipped without savepoints and the batch goes on.

use saveslot_core::load::{
    BatchReport, LoadSpec, LoadTarget, RowFailure, insert_sql, truncate_sql,
};
use saveslot_core::{Cell, CoreError, EngineKind, dialect_for};

use crate::Engine;
use crate::error::db_error;

impl Engine {
    /// Open the load's transaction, create and empty the table as asked.
    pub fn load_begin(&mut self, spec: &LoadSpec) -> Result<(), CoreError> {
        if self.info().read_only {
            return Err(CoreError::Invalid(
                "this connection is read-only, so nothing can be loaded".into(),
            ));
        }
        let conn = self.conn();
        if !conn.is_autocommit() {
            return Err(CoreError::Invalid(
                "a transaction is already open on this session".into(),
            ));
        }
        let d = dialect_for(EngineKind::Sqlite);
        let mut sql = vec!["BEGIN IMMEDIATE".to_owned()];
        sql.extend(spec.setup_sql.iter().cloned());
        if spec.truncate {
            sql.push(truncate_sql(d, &spec.target)?);
        }
        for s in &sql {
            if let Err(e) = conn.execute_batch(s) {
                let _ = conn.execute_batch("ROLLBACK");
                return Err(db_error(&e, s).into());
            }
        }
        Ok(())
    }

    /// Insert `rows`; refused rows are reported, the rest stay.
    pub fn load_rows(
        &mut self,
        target: &LoadTarget,
        rows: &[Vec<Cell>],
        stop_at_first: bool,
    ) -> Result<BatchReport, CoreError> {
        let sql = insert_sql(dialect_for(EngineKind::Sqlite), target, 1)?;
        let conn = self.conn();
        let mut stmt = conn
            .prepare_cached(&sql)
            .map_err(|e| CoreError::from(db_error(&e, &sql)))?;
        let width = target.columns.len();
        let mut indexes = Vec::with_capacity(width);
        for i in 1..=width {
            let idx = stmt
                .parameter_index(&format!("${i}"))
                .map_err(|e| CoreError::from(db_error(&e, &sql)))?;
            indexes.push(idx);
        }
        let mut report = BatchReport::default();
        for (index, row) in rows.iter().enumerate() {
            if row.len() != width {
                return Err(CoreError::Invalid(format!(
                    "row {} has {} values for {width} columns",
                    index + 1,
                    row.len()
                )));
            }
            let run = (|| {
                for (cell, idx) in row.iter().zip(&indexes) {
                    if let Some(idx) = idx {
                        stmt.raw_bind_parameter(*idx, cell.as_str())?;
                    }
                }
                stmt.raw_execute()
            })();
            match run {
                Ok(_) => report.loaded += 1,
                Err(e) => {
                    report.failed.push(RowFailure {
                        index,
                        error: db_error(&e, &sql),
                    });
                    if stop_at_first {
                        break;
                    }
                }
            }
        }
        Ok(report)
    }

    /// `COMMIT` and open the next transaction (`commit_every`).
    pub fn load_commit_and_continue(&mut self) -> Result<(), CoreError> {
        self.conn()
            .execute_batch("COMMIT; BEGIN IMMEDIATE")
            .map_err(|e| db_error(&e, "COMMIT").into())
    }

    pub fn load_finish(&mut self, finish_sql: &[String]) -> Result<(), CoreError> {
        let conn = self.conn();
        for s in finish_sql {
            if let Err(e) = conn.execute_batch(s) {
                let _ = conn.execute_batch("ROLLBACK");
                return Err(db_error(&e, s).into());
            }
        }
        conn.execute_batch("COMMIT").map_err(|e| {
            let _ = conn.execute_batch("ROLLBACK");
            db_error(&e, "COMMIT").into()
        })
    }

    pub fn load_abort(&mut self) {
        let conn = self.conn();
        if !conn.is_autocommit() {
            let _ = conn.execute_batch("ROLLBACK");
        }
    }
}
