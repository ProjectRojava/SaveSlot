//! Where a session is in a transaction, and holding a read-only one to reading.

use duckdb::Connection;
use saveslot_core::TxStatus;

/// DuckDB cannot say (`is_autocommit` is always true), so it is asked for the transaction's number
/// twice: inside a transaction it stays, outside one every statement gets its own. When it cannot
/// be told, the answer is `Idle`, which has a read-only session start a transaction of its own
/// rather than run a statement without one.
pub(crate) fn status(conn: &Connection) -> TxStatus {
    let number = || {
        conn.query_row("SELECT txid_current()::VARCHAR", [], |row| {
            row.get::<_, String>(0)
        })
    };
    match (number(), number()) {
        (Ok(first), Ok(second)) if first == second => TxStatus::InTransaction,
        (Err(e), _) if e.to_string().contains("transaction is aborted") => TxStatus::Failed,
        _ => TxStatus::Idle,
    }
}

/// Ends the transaction, if there is one. An interrupt is sent again until the session is idle, so
/// one can land on the `ROLLBACK` itself.
pub(crate) fn rollback(conn: &Connection) {
    for _ in 0..3 {
        if status(conn) == TxStatus::Idle {
            return;
        }
        let _ = conn.execute_batch("ROLLBACK");
    }
}
