//! Running a previewed schema change on MySQL and MariaDB. DDL commits by itself there (there is
//! no `TRANSACTIONAL_DDL`), so the statements run one by one in autocommit and a failure part-way
//! says how many of them took effect; the UI says so before anything runs.
//!
//! Each statement carries the schema it works in, so nothing here changes the session's current
//! database. A statement with a body (`needs_delimiter`) is sent as one text: `DELIMITER` is a
//! client command and the server takes the whole text as a single statement.

use saveslot_core::{CoreError, SchemaError, SchemaOutcome, SchemaStatement};

use crate::connect::Connection;
use crate::error::MySqlError;

/// The refusal of an all-or-nothing run. Kept apart from [`run_schema`] so that it is decided
/// before the connection is touched.
pub fn refuse_atomic(atomic: bool) -> Result<(), SchemaError> {
    if atomic {
        Err(SchemaError::NotTransactional)
    } else {
        Ok(())
    }
}

/// Runs `statements` in order. The first failure stops the run; `applied` in the error is the
/// number of statements before it, all of which are committed.
#[allow(clippy::result_large_err)]
pub async fn run_schema(
    conn: &mut Connection,
    statements: &[SchemaStatement],
    atomic: bool,
) -> Result<SchemaOutcome, SchemaError> {
    refuse_atomic(atomic)?;
    // No MySQL generator emits a row check; running one as a plain statement would ignore its rows.
    if statements.iter().any(|s| s.must_return_nothing) {
        return Err(SchemaError::Session(
            "row checks are not supported on this server".into(),
        ));
    }
    for (n, st) in statements.iter().enumerate() {
        if let Err(e) = conn.run(&st.sql, &[], None).await {
            return Err(failure(e, st, n));
        }
    }
    Ok(SchemaOutcome {
        statements: statements.len(),
    })
}

fn failure(e: MySqlError, st: &SchemaStatement, n: usize) -> SchemaError {
    // A lost connection or a killed statement: the server may have finished the change before
    // the answer was lost, and a half-finished `ALTER` may carry on. Never retried.
    if matches!(e, MySqlError::Lost(_) | MySqlError::Cancelled) {
        return SchemaError::Ambiguous {
            applied: n,
            message: e.to_string(),
        };
    }
    match e.into_core_for(&st.sql) {
        CoreError::Db(error) => SchemaError::Db {
            statement: n,
            applied: n,
            error,
        },
        other => SchemaError::Session(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_atomic_request_is_refused_with_the_capability_it_lacks() {
        let err = refuse_atomic(true).expect_err("refused");
        assert!(matches!(err, SchemaError::NotTransactional));
        assert!(err.to_string().contains("TRANSACTIONAL_DDL"), "{err}");
        assert!(refuse_atomic(false).is_ok());
    }
}
