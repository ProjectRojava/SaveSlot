//! SQLite errors as [`DbError`]s. SQLite has result codes, not SQLSTATEs; the common ones are
//! mapped to the PostgreSQL code with the same meaning so cancel detection, conflict handling and
//! hints work unchanged. The SQLite code is kept in `detail`.

use rusqlite::ffi;
use saveslot_core::DbError;

pub fn db_error(e: &rusqlite::Error, sql: &str) -> DbError {
    let (code, msg, offset) = match e {
        rusqlite::Error::SqliteFailure(err, msg) => (
            Some(*err),
            msg.clone().unwrap_or_else(|| err.to_string()),
            None,
        ),
        rusqlite::Error::SqlInputError {
            error, msg, offset, ..
        } => (Some(*error), msg.clone(), Some(*offset)),
        other => (None, other.to_string(), None),
    };
    let sqlstate = code.map_or("XX000", |c| sqlstate(c, &msg));
    // SQLite reports a byte offset; positions are 1-based characters, as PostgreSQL's.
    let position = offset
        .and_then(|o| usize::try_from(o).ok())
        .filter(|o| *o <= sql.len() && sql.is_char_boundary(*o))
        .and_then(|o| u32::try_from(sql[..o].chars().count() + 1).ok());
    DbError {
        sqlstate: sqlstate.into(),
        severity: "ERROR".into(),
        message: msg,
        detail: code.map(|c| format!("SQLite result code {}", c.extended_code)),
        hint: None,
        position,
        context: None,
    }
}

fn sqlstate(e: ffi::Error, msg: &str) -> &'static str {
    use ffi::ErrorCode as C;
    match e.code {
        C::OperationInterrupted => "57014",
        C::ReadOnly => "25006",
        C::DatabaseBusy | C::DatabaseLocked => "55P03",
        C::TypeMismatch => "42804",
        C::ConstraintViolation => match e.extended_code {
            ffi::SQLITE_CONSTRAINT_UNIQUE | ffi::SQLITE_CONSTRAINT_PRIMARYKEY => "23505",
            ffi::SQLITE_CONSTRAINT_FOREIGNKEY => "23503",
            ffi::SQLITE_CONSTRAINT_NOTNULL => "23502",
            ffi::SQLITE_CONSTRAINT_CHECK => "23514",
            _ => "23000",
        },
        C::CannotOpen | C::NotADatabase | C::DatabaseCorrupt | C::SystemIoFailure => "58030",
        _ => {
            let m = msg.to_lowercase();
            if m.starts_with("no such table") {
                "42P01"
            } else if m.starts_with("no such column") {
                "42703"
            } else if m.contains("syntax error") || m.contains("incomplete input") {
                "42601"
            } else if m.contains("already exists") {
                "42P07"
            } else if m.contains("attempt to write a readonly database") {
                "25006"
            } else {
                "42000"
            }
        }
    }
}
