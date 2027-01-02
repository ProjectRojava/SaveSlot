//! Applying an edit plan in one transaction (design §10, ADR-109 §11). Each statement has to change
//! exactly the rows it says, or the whole plan is rolled back as a conflict. A write conflict with
//! another session's open transaction is retried. DuckDB runs in this process, so a refused
//! `COMMIT` is a failure and never an ambiguous commit.

use duckdb::Connection;
use saveslot_core::{
    ApplyError, ApplyOptions, ApplyOutcome, Cell, ChangeRef, Chaos, EditPlan, PlannedStatement,
    TxStatus, retry_backoff,
};

use crate::Engine;
use crate::gate::{self, GATE};
use crate::text::{Text, duck_error};
use crate::tx;

/// DuckDB's write conflicts, as `db_error` codes them.
const WRITE_CONFLICT: &str = "40001";

type Inserted = Vec<(u64, Vec<Option<String>>)>;

#[derive(Debug)]
enum Stopped {
    Retry,
    Fail(ApplyError),
}

impl Engine {
    #[allow(clippy::result_large_err)]
    pub fn apply(
        &mut self,
        plan: &EditPlan,
        opts: ApplyOptions,
    ) -> Result<ApplyOutcome, ApplyError> {
        if self.info().read_only {
            return Err(ApplyError::ReadOnly);
        }
        if self.tx_status() != TxStatus::Idle {
            return Err(ApplyError::Session(
                "a transaction is already open on this session".into(),
            ));
        }
        let max = opts.max_attempts.max(1);
        for attempt in 1..=max {
            let tried = {
                // Held for one attempt: the session in the way has to be able to commit.
                let Some(_alone) = GATE.apply(gate::WAIT) else {
                    return Err(ApplyError::Session(
                        "another tab is writing to a DuckDB database; nothing was applied. Apply \
                         again when it has finished."
                            .into(),
                    ));
                };
                run_once(self.connection(), plan, opts.chaos, attempt)
            };
            match tried {
                Ok(inserted) => {
                    return Ok(ApplyOutcome {
                        statements: plan.statements.len(),
                        attempts: attempt,
                        inserted,
                    });
                }
                Err(Stopped::Fail(e)) => return Err(e),
                Err(Stopped::Retry) if attempt < max => {
                    std::thread::sleep(retry_backoff(attempt));
                }
                Err(Stopped::Retry) => break,
            }
        }
        Err(ApplyError::RetriesExhausted { attempts: max })
    }
}

/// One attempt. The transaction is over when it returns.
#[allow(clippy::result_large_err)]
fn run_once(
    conn: &Connection,
    plan: &EditPlan,
    chaos: Chaos,
    attempt: u32,
) -> Result<Inserted, Stopped> {
    conn.execute_batch("BEGIN")
        .map_err(|e| Stopped::Fail(ApplyError::Session(duck_error(&e, "BEGIN", 0).message)))?;
    let inserted = run_statements(conn, &plan.statements).and_then(|inserted| {
        // There is no connection to kill, so `Chaos::KillBeforeCommit` does nothing here.
        if matches!(chaos, Chaos::SerializationFailures(n) if attempt <= n) {
            return Err(Stopped::Retry);
        }
        conn.execute_batch("COMMIT").map_err(|e| {
            let error = duck_error(&e, "COMMIT", 0);
            if error.sqlstate == WRITE_CONFLICT {
                Stopped::Retry
            } else {
                Stopped::Fail(ApplyError::Db {
                    origin: None,
                    error,
                })
            }
        })?;
        Ok(inserted)
    });
    if inserted.is_err() {
        tx::rollback(conn);
    }
    inserted
}

#[allow(clippy::result_large_err)]
fn run_statements(conn: &Connection, statements: &[PlannedStatement]) -> Result<Inserted, Stopped> {
    let mut inserted = Vec::new();
    for st in statements {
        let text = Text {
            conn,
            sql: &st.sql,
            binds: &st.params,
        };
        // Only an insert returns anything: DuckDB refuses `UPDATE … RETURNING` falsely on a table
        // that a foreign key points to.
        let done = if st.returning.is_empty() {
            text.changed(&st.sql).map(|changed| (changed, None))
        } else {
            text.all(&st.sql, 0).map(|(_, columns)| {
                let count = columns.first().map_or(0, Vec::len) as u64;
                let row = columns
                    .iter()
                    .map(|c| c.first().and_then(Cell::as_str).map(str::to_owned))
                    .collect::<Vec<_>>();
                (count, Some(row))
            })
        };
        let (count, row) = done.map_err(|error| {
            if error.sqlstate == WRITE_CONFLICT {
                Stopped::Retry
            } else {
                Stopped::Fail(ApplyError::Db {
                    origin: Some(st.origin.clone()),
                    error,
                })
            }
        })?;
        if count != st.expect_rows as u64 {
            return Err(Stopped::Fail(ApplyError::Conflict {
                origin: st.origin.clone(),
            }));
        }
        if let (ChangeRef::Insert(id), Some(row)) = (&st.origin, row) {
            inserted.push((*id, row));
        }
    }
    Ok(inserted)
}

#[cfg(test)]
mod tests {
    use saveslot_core::StatementKind;

    use super::*;

    fn statement(sql: &str) -> PlannedStatement {
        PlannedStatement {
            sql: sql.into(),
            params: vec![],
            origin: ChangeRef::Insert(1),
            kind: StatementKind::Update,
            expect_rows: 1,
            returning: vec![],
            fetch_after: None,
        }
    }

    fn count(conn: &Connection, sql: &str) -> i64 {
        conn.query_row(sql, [], |row| row.get(0)).unwrap()
    }

    /// The gate keeps SaveSlot's own sessions from doing this, so it runs one attempt without it.
    #[test]
    #[allow(clippy::result_large_err)]
    fn a_failed_commit_rolls_back_and_is_never_ambiguous() {
        let mine = Connection::open_in_memory().unwrap();
        let other = mine.try_clone().unwrap();
        mine.execute_batch(
            "SET errors_as_json = true; CREATE TABLE phase19_t (id INTEGER PRIMARY KEY); \
             CREATE TABLE phase19_u (v INTEGER); INSERT INTO phase19_u VALUES (1)",
        )
        .unwrap();
        other
            .execute_batch("BEGIN; INSERT INTO phase19_t VALUES (5)")
            .unwrap();
        let plan = EditPlan {
            statements: vec![
                statement("UPDATE phase19_u SET v = 2 WHERE v = 1"),
                statement("INSERT INTO phase19_t VALUES (5)"),
                // Long enough for the other session to commit before this attempt does.
                statement(
                    "UPDATE phase19_u SET v = v \
                     WHERE (SELECT sum(range) FROM range(3000000000)) > 0",
                ),
            ],
            ..EditPlan::default()
        };
        let stopped = std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(300));
                other.execute_batch("COMMIT").unwrap();
            });
            run_once(&mine, &plan, Chaos::None, 1)
        });
        let Err(Stopped::Fail(ApplyError::Db { origin, error })) = stopped else {
            panic!("{stopped:?}")
        };
        assert_eq!((origin, error.sqlstate.as_str()), (None, "23505"));
        assert_eq!(tx::status(&mine), TxStatus::Idle);
        assert_eq!(count(&mine, "SELECT v FROM phase19_u"), 1);
    }
}
