//! Running a schema change on SQLite (ADR-059): `Before` statements, one `BEGIN IMMEDIATE`
//! transaction, then `After` statements. SQLite has no serialization failures to retry and a
//! local file no ambiguous commit.

use saveslot_core::{Placement, SchemaError, SchemaOutcome, SchemaStatement};

use crate::Engine;
use crate::error::db_error;

impl Engine {
    pub fn run_schema(
        &mut self,
        statements: &[SchemaStatement],
        atomic: bool,
    ) -> Result<SchemaOutcome, SchemaError> {
        if self.info().read_only {
            return Err(SchemaError::ReadOnly);
        }
        let conn = self.conn();
        if !conn.is_autocommit() {
            return Err(SchemaError::Session(
                "a transaction is already open on this session".into(),
            ));
        }
        let failure =
            |e: rusqlite::Error, sql: &str, statement: usize, applied: usize| SchemaError::Db {
                statement,
                applied,
                error: Box::new(db_error(&e, sql)),
            };
        let done = SchemaOutcome {
            statements: statements.len(),
        };
        if !atomic {
            for (n, st) in statements.iter().enumerate() {
                conn.execute_batch(&st.sql)
                    .map_err(|e| failure(e, &st.sql, n, n))?;
            }
            return Ok(done);
        }
        let placed = |p: Placement| {
            statements
                .iter()
                .enumerate()
                .filter(move |(_, s)| s.placement == p)
        };
        let mut ran_before = false;
        let body = (|| {
            for (n, st) in placed(Placement::Before) {
                conn.execute_batch(&st.sql)
                    .map_err(|e| failure(e, &st.sql, n, 0))?;
                ran_before = true;
            }
            conn.execute_batch("BEGIN IMMEDIATE")
                .map_err(|e| failure(e, "BEGIN IMMEDIATE", 0, 0))?;
            for (n, st) in placed(Placement::Transaction) {
                if st.must_return_nothing {
                    let found =
                        returns_rows(conn, &st.sql).map_err(|e| failure(e, &st.sql, n, 0))?;
                    if found {
                        return Err(SchemaError::Session(format!(
                            "{} was left unchanged: rows would break a foreign key",
                            st.object
                        )));
                    }
                } else {
                    conn.execute_batch(&st.sql)
                        .map_err(|e| failure(e, &st.sql, n, 0))?;
                }
            }
            conn.execute_batch("COMMIT")
                .map_err(|e| failure(e, "COMMIT", statements.len(), 0))
        })();
        if body.is_err() && !conn.is_autocommit() {
            let _ = conn.execute_batch("ROLLBACK");
        }
        if body.is_ok() || ran_before {
            let committed = if body.is_ok() {
                placed(Placement::Transaction).count()
            } else {
                0
            };
            for (n, st) in placed(Placement::After) {
                let after = conn
                    .execute_batch(&st.sql)
                    .map_err(|e| failure(e, &st.sql, n, committed));
                // A failed change reports its own error, not the clean-up's.
                if body.is_ok() {
                    after?;
                }
            }
        }
        body.map(|()| done)
    }
}

fn returns_rows(conn: &rusqlite::Connection, sql: &str) -> rusqlite::Result<bool> {
    let mut statement = conn.prepare(sql)?;
    Ok(statement.query([])?.next()?.is_some())
}

#[cfg(test)]
mod tests {
    use saveslot_core::{ConnectionProfile, SqliteOpenMode, SqliteSettings};

    use super::*;

    fn engine(dir: &std::path::Path, mode: SqliteOpenMode) -> Engine {
        let mut s = SqliteSettings::new(dir.join("phase14.sqlite"));
        s.open_mode = mode;
        Engine::open(&ConnectionProfile::sqlite("phase14", s)).expect("open")
    }

    fn at(sql: &str, placement: Placement) -> SchemaStatement {
        SchemaStatement {
            placement,
            ..SchemaStatement::new(sql, "main.t")
        }
    }

    fn scalar(e: &Engine, sql: &str) -> i64 {
        e.conn().query_row(sql, [], |r| r.get(0)).expect("query")
    }

    #[test]
    fn a_failed_change_rolls_back_and_still_runs_the_after_statements() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut e = engine(dir.path(), SqliteOpenMode::Create);
        e.conn()
            .execute_batch("PRAGMA foreign_keys = on")
            .expect("pragma");
        let change = [
            at("PRAGMA foreign_keys = off", Placement::Before),
            at("CREATE TABLE phase14_a (x)", Placement::Transaction),
            at("CREATE TABLE phase14_a (x)", Placement::Transaction),
            at("PRAGMA foreign_keys = on", Placement::After),
        ];
        let err = e.run_schema(&change, true).expect_err("the second fails");
        assert!(matches!(
            err,
            SchemaError::Db {
                statement: 2,
                applied: 0,
                ..
            }
        ));
        assert_eq!(
            scalar(
                &e,
                "SELECT count(*) FROM sqlite_schema WHERE name = 'phase14_a'"
            ),
            0
        );
        assert_eq!(scalar(&e, "PRAGMA foreign_keys"), 1);
        assert!(e.conn().is_autocommit());
    }

    #[test]
    fn a_read_only_file_is_refused_before_anything_runs() {
        let dir = tempfile::tempdir().expect("tempdir");
        drop(engine(dir.path(), SqliteOpenMode::Create));
        let mut e = engine(dir.path(), SqliteOpenMode::ReadOnly);
        let change = [at("CREATE TABLE phase14_a (x)", Placement::Transaction)];
        assert!(matches!(
            e.run_schema(&change, true),
            Err(SchemaError::ReadOnly)
        ));
    }
}
