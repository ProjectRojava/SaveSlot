//! Apply an edit plan in one transaction (design §10): `BEGIN IMMEDIATE` takes the write lock up
//! front, so no other writer can slip in between the optimistic checks and `COMMIT`. A row-count
//! mismatch is a conflict and rolls everything back. SQLite has no serialization failures to
//! retry, and a local file has no ambiguous commit: a failed `COMMIT` leaves the transaction
//! open, so it is rolled back and reported.

use saveslot_core::{ApplyError, ApplyOptions, ApplyOutcome, ChangeRef, EditPlan, StatementKind};

use crate::Engine;
use crate::error::db_error;

impl Engine {
    #[allow(clippy::result_large_err)]
    pub fn apply(
        &mut self,
        plan: &EditPlan,
        _opts: ApplyOptions,
    ) -> Result<ApplyOutcome, ApplyError> {
        if self.info().read_only {
            return Err(ApplyError::ReadOnly);
        }
        let conn = self.conn();
        if !conn.is_autocommit() {
            return Err(ApplyError::Session(
                "a transaction is already open on this session".into(),
            ));
        }
        conn.execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| ApplyError::Db {
                origin: None,
                error: db_error(&e, "BEGIN IMMEDIATE"),
            })?;
        let rollback = || {
            let _ = conn.execute_batch("ROLLBACK");
        };
        let mut outcome = ApplyOutcome {
            statements: plan.statements.len(),
            attempts: 1,
            inserted: Vec::new(),
        };
        for st in &plan.statements {
            let fail = |e: rusqlite::Error| ApplyError::Db {
                origin: Some(st.origin.clone()),
                error: db_error(&e, &st.sql),
            };
            let rows = (|| -> rusqlite::Result<Vec<Vec<Option<String>>>> {
                let mut stmt = conn.prepare(&st.sql)?;
                crate::bind_named(&mut stmt, &st.params)?;
                let n = stmt.column_count();
                let mut out = Vec::new();
                let mut rows = stmt.raw_query();
                while let Some(row) = rows.next()? {
                    let cells = crate::read_row(conn, row, n)?;
                    out.push(
                        cells
                            .into_iter()
                            .map(|c| c.as_str().map(str::to_owned))
                            .collect(),
                    );
                }
                Ok(out)
            })();
            let rows = match rows {
                Ok(r) => r,
                Err(e) => {
                    rollback();
                    return Err(fail(e));
                }
            };
            if rows.len() != st.expect_rows {
                rollback();
                return Err(ApplyError::Conflict {
                    origin: st.origin.clone(),
                });
            }
            if st.kind == StatementKind::Insert
                && let ChangeRef::Insert(id) = &st.origin
                && let Some(row) = rows.into_iter().next()
            {
                outcome.inserted.push((*id, row));
            }
        }
        if let Err(e) = conn.execute_batch("COMMIT") {
            rollback();
            return Err(ApplyError::Db {
                origin: None,
                error: db_error(&e, "COMMIT"),
            });
        }
        Ok(outcome)
    }
}
