//! Running a schema change on DuckDB (ADR-059), in one transaction when asked. A statement can hold
//! the user's own SQL, in a default or a view, so each is checked as a typed one is, before any
//! runs.

use saveslot_core::{DbError, SchemaError, SchemaOutcome, SchemaStatement, TxStatus};

use crate::Engine;
use crate::engine::permitted;
use crate::gate::{self, GATE};
use crate::text::duck_error;
use crate::tx;

fn failed(error: DbError, statement: usize, applied: usize) -> SchemaError {
    SchemaError::Db {
        statement,
        applied,
        error: Box::new(error),
    }
}

impl Engine {
    pub fn run_schema(
        &mut self,
        statements: &[SchemaStatement],
        atomic: bool,
    ) -> Result<SchemaOutcome, SchemaError> {
        if self.info().read_only {
            return Err(SchemaError::ReadOnly);
        }
        if self.tx_status() != TxStatus::Idle {
            return Err(SchemaError::Session(
                "a transaction is already open on this session".into(),
            ));
        }
        // No DuckDB change asks for one, and run as a plain statement its rows would be ignored.
        if statements.iter().any(|s| s.must_return_nothing) {
            return Err(SchemaError::Session(
                "row checks are not supported on this database".into(),
            ));
        }
        let conn = self.connection();
        for (n, st) in statements.iter().enumerate() {
            permitted(conn, &st.sql, &[]).map_err(|e| failed(e, n, 0))?;
        }
        let Some(_pass) = GATE.commit(gate::WAIT) else {
            return Err(SchemaError::Session(
                "an edit is being applied to a DuckDB database; nothing was changed".into(),
            ));
        };
        let run = |sql: &str, n: usize, applied: usize| {
            conn.execute_batch(sql)
                .map_err(|e| failed(duck_error(&e, sql, 0), n, applied))
        };
        let done = SchemaOutcome {
            statements: statements.len(),
        };
        if !atomic {
            for (n, st) in statements.iter().enumerate() {
                run(&st.sql, n, n)?;
            }
            return Ok(done);
        }
        run("BEGIN", 0, 0)?;
        let changed = statements
            .iter()
            .enumerate()
            .try_for_each(|(n, st)| run(&st.sql, n, 0))
            .and_then(|()| run("COMMIT", statements.len(), 0));
        if changed.is_err() {
            tx::rollback(conn);
        }
        changed.map(|()| done)
    }
}
