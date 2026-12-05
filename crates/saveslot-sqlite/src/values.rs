//! SQLite values as text, matching what `CAST(x AS TEXT)` gives (the dialect's `text_expr`), so a
//! value read here and the same value read by a page query compare equal.

use rusqlite::Connection;
use rusqlite::types::ValueRef;
use saveslot_core::Cell;

pub fn value_text(conn: &Connection, v: ValueRef<'_>) -> Cell {
    match v {
        ValueRef::Null => Cell::Null,
        ValueRef::Integer(i) => Cell::text(i.to_string()),
        ValueRef::Real(f) => Cell::text(real_text(conn, f)),
        ValueRef::Text(t) => Cell::text(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => {
            let mut s = String::with_capacity(2 + b.len() * 2);
            s.push_str("\\x");
            for byte in b {
                s.push_str(&format!("{byte:02x}"));
            }
            Cell::text(s)
        }
    }
}

/// SQLite's own text form of a REAL, as `CAST(x AS TEXT)` renders it (the digits it uses depend on
/// the SQLite version and a per-connection setting, so it is asked rather than imitated).
pub fn real_text(conn: &Connection, f: f64) -> String {
    conn.prepare_cached("SELECT CAST(?1 AS TEXT)")
        .and_then(|mut s| s.query_row([f], |r| r.get::<_, String>(0)))
        .unwrap_or_else(|_| format!("{f:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reals_render_as_sqlite_casts_them() {
        let conn = Connection::open_in_memory().unwrap();
        let cast = |f: f64| -> String {
            conn.query_row("SELECT CAST(?1 AS TEXT)", [f], |r| r.get(0))
                .unwrap()
        };
        for f in [0.1, 1e15, 7.724304112721515e221, -2.5e-7] {
            assert_eq!(real_text(&conn, f), cast(f));
        }
        assert_eq!(real_text(&conn, 1.5), "1.5");
    }

    #[test]
    fn blobs_are_hex_and_text_stays_text() {
        let conn = Connection::open_in_memory().unwrap();
        assert_eq!(
            value_text(&conn, ValueRef::Blob(&[0, 0xab, 0x10])),
            Cell::text("\\x00ab10")
        );
        assert_eq!(value_text(&conn, ValueRef::Integer(-7)), Cell::text("-7"));
        assert_eq!(value_text(&conn, ValueRef::Null), Cell::Null);
    }
}
