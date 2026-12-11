//! Backing up and restoring a SQLite database (Phase 13g, IO-7).
//!
//! A backup uses SQLite's online backup API, page by page, so it is consistent even while other
//! connections write. A restore attaches the backup and copies it into this database in one
//! transaction: every table of the backup replaces the rows of the table of the same name (created
//! when missing), then the backup's missing indexes, views and triggers are created. Tables that
//! only exist here are left alone. Foreign keys are checked at the commit, so tables can be
//! filled in any order.

use std::path::Path;
use std::time::Duration;

use rusqlite::backup::{Backup, StepResult};
use rusqlite::{Connection, OpenFlags};
use saveslot_core::CoreError;

use crate::Engine;
use crate::error::db_error;

/// Pages copied per step of a backup; other connections may write between steps.
const PAGES_PER_STEP: i32 = 256;

/// The schema name the backup is attached as during a restore.
const ATTACHED: &str = "saveslot_restore";

/// What a restore did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RestoreReport {
    pub tables: usize,
    pub rows: u64,
    /// Indexes, views and triggers created from the backup.
    pub objects: usize,
}

impl Engine {
    /// Write a consistent copy of the main database to `path` (which must not exist yet);
    /// `progress` gets (pages done, pages in all) after each step and returns `false` to stop,
    /// which removes the partial file.
    pub fn backup_to(
        &mut self,
        path: &Path,
        mut progress: impl FnMut(u64, u64) -> bool,
    ) -> Result<(), CoreError> {
        if path.exists() {
            return Err(CoreError::Invalid(format!(
                "{} already exists; choose a new file",
                path.display()
            )));
        }
        let mut dest = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        )
        .map_err(|e| CoreError::from(db_error(&e, "open the backup file")))?;
        let result = (|| {
            let backup = Backup::new(self.conn(), &mut dest)
                .map_err(|e| CoreError::from(db_error(&e, "backup")))?;
            loop {
                let step = backup
                    .step(PAGES_PER_STEP)
                    .map_err(|e| CoreError::from(db_error(&e, "backup")))?;
                let p = backup.progress();
                let total = p.pagecount.max(0) as u64;
                if !progress(total.saturating_sub(p.remaining.max(0) as u64), total) {
                    return Err(CoreError::Cancelled);
                }
                match step {
                    StepResult::Done => return Ok(()),
                    StepResult::More => {}
                    // Another connection holds a lock: wait a little and go on.
                    StepResult::Busy | StepResult::Locked => {
                        std::thread::sleep(Duration::from_millis(50))
                    }
                    _ => {}
                }
            }
        })();
        drop(dest);
        if result.is_err() {
            let _ = std::fs::remove_file(path);
        }
        result
    }

    /// Replace this database's tables with those of the backup at `path` (see the module docs).
    pub fn restore_from(&mut self, path: &Path) -> Result<RestoreReport, CoreError> {
        if !path.is_file() {
            return Err(CoreError::Invalid(format!(
                "{} is not a file",
                path.display()
            )));
        }
        let conn = self.conn();
        if !conn.is_autocommit() {
            return Err(CoreError::Invalid(
                "a transaction is open on this connection; finish it first".into(),
            ));
        }
        let attach = format!("ATTACH DATABASE ?1 AS {ATTACHED}");
        conn.execute(&attach, [path.to_string_lossy()])
            .map_err(|e| CoreError::from(db_error(&e, &attach)))?;
        let result = restore_attached(conn);
        if result.is_err() {
            let _ = conn.execute_batch("ROLLBACK");
        }
        let _ = conn.execute_batch(&format!("DETACH DATABASE {ATTACHED}"));
        result
    }
}

fn restore_attached(conn: &Connection) -> Result<RestoreReport, CoreError> {
    let run = |sql: &str| {
        conn.execute_batch(sql)
            .map_err(|e| CoreError::from(db_error(&e, sql)))
    };
    // (type, name, table, sql) of the backup's schema: virtual tables, tables, then the rest.
    let schema: Vec<(String, String, String, Option<String>)> = {
        let sql = format!(
            "SELECT type, name, tbl_name, sql FROM {ATTACHED}.sqlite_schema \
             WHERE name NOT LIKE 'sqlite_%' \
             ORDER BY CASE WHEN type = 'table' AND upper(sql) LIKE 'CREATE VIRTUAL TABLE%' THEN 0 \
             WHEN type = 'table' THEN 1 WHEN type = 'index' THEN 2 WHEN type = 'view' THEN 3 ELSE 4 END"
        );
        let mut st = conn
            .prepare(&sql)
            .map_err(|e| CoreError::from(db_error(&e, &sql)))?;
        let rows = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .map_err(|e| CoreError::from(db_error(&e, &sql)))?;
        rows.collect::<Result<_, _>>()
            .map_err(|e| CoreError::from(db_error(&e, &sql)))?
    };
    let exists = |kind: &str, name: &str| -> Result<bool, CoreError> {
        let sql = "SELECT count(*) FROM main.sqlite_schema WHERE type = ?1 AND name = ?2";
        conn.query_row(sql, [kind, name], |r| r.get::<_, i64>(0))
            .map(|n| n > 0)
            .map_err(|e| CoreError::from(db_error(&e, sql)))
    };
    run("BEGIN IMMEDIATE")?;
    run("PRAGMA defer_foreign_keys = ON")?;
    let mut report = RestoreReport::default();
    for (kind, name, _table, sql) in &schema {
        let q = quote(name);
        match kind.as_str() {
            "table" => {
                let Some(create) = sql else { continue };
                if create
                    .to_ascii_uppercase()
                    .starts_with("CREATE VIRTUAL TABLE")
                {
                    // A virtual table (FTS, R*Tree) keeps its rows in shadow tables, which come
                    // next as ordinary tables; creating it first makes them, so they are filled.
                    if !exists("table", name)? {
                        run(create)?;
                        report.objects += 1;
                    }
                    continue;
                }
                if exists("table", name)? {
                    run(&format!("DELETE FROM main.{q}"))?;
                } else {
                    // Unqualified, the statement creates the table in `main`.
                    run(create)?;
                }
                let copied = conn
                    .execute(
                        &format!("INSERT INTO main.{q} SELECT * FROM {ATTACHED}.{q}"),
                        [],
                    )
                    .map_err(|e| CoreError::from(db_error(&e, &format!("restore {name}"))))?;
                report.tables += 1;
                report.rows += copied as u64;
            }
            "index" | "view" | "trigger" => {
                let Some(create) = sql else { continue };
                if !exists(kind, name)? {
                    run(create)?;
                    report.objects += 1;
                }
            }
            _ => {}
        }
    }
    run("COMMIT")?;
    Ok(report)
}

fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

#[cfg(test)]
mod tests {
    use saveslot_core::{ConnectionProfile, SqliteOpenMode, SqliteSettings};

    use super::*;

    fn engine(path: &Path) -> Engine {
        let mut s = SqliteSettings::new(path.to_path_buf());
        s.open_mode = SqliteOpenMode::Create;
        Engine::open(&ConnectionProfile::sqlite("t", s)).unwrap()
    }

    #[test]
    fn a_backup_restores_into_a_changed_database() {
        let dir = tempfile::tempdir().unwrap();
        let mut e = engine(&dir.path().join("main.sqlite"));
        e.conn()
            .execute_batch(
                "CREATE TABLE parent (id INTEGER PRIMARY KEY, name TEXT);
                 CREATE TABLE child (id INTEGER PRIMARY KEY, parent_id INTEGER REFERENCES parent(id));
                 CREATE INDEX child_parent ON child (parent_id);
                 CREATE VIEW names AS SELECT name FROM parent;
                 INSERT INTO parent VALUES (1, 'a'), (2, 'b');
                 INSERT INTO child VALUES (10, 1), (11, 2);",
            )
            .unwrap();
        let backup = dir.path().join("backup.sqlite");
        let mut seen = Vec::new();
        e.backup_to(&backup, |done, all| {
            seen.push((done, all));
            true
        })
        .unwrap();
        assert!(seen.last().is_some_and(|(d, a)| d == a && *a > 0));
        assert!(
            e.backup_to(&backup, |_, _| true).is_err(),
            "never overwrites"
        );
        let stopped = dir.path().join("stopped.sqlite");
        assert!(e.backup_to(&stopped, |_, _| false).is_err());
        assert!(!stopped.exists(), "a stopped backup leaves no file");
        // Change everything, drop a table and the view, add a table of our own.
        e.conn()
            .execute_batch(
                "DELETE FROM child; DELETE FROM parent; INSERT INTO parent VALUES (3, 'c');
                 DROP VIEW names; DROP INDEX child_parent;
                 CREATE TABLE mine (x); INSERT INTO mine VALUES (1);",
            )
            .unwrap();
        let report = e.restore_from(&backup).unwrap();
        assert_eq!(
            report,
            RestoreReport {
                tables: 2,
                rows: 4,
                objects: 2
            }
        );
        let names: String = e
            .conn()
            .query_row("SELECT group_concat(name, ',') FROM names", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(names, "a,b");
        let mine: i64 = e
            .conn()
            .query_row("SELECT count(*) FROM mine", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mine, 1, "tables only here are left alone");
    }

    #[test]
    fn a_full_text_table_restores_with_its_rows() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.sqlite");
        let mut o = engine(&src);
        o.conn()
            .execute_batch(
                "CREATE VIRTUAL TABLE docs USING fts5(body);
                 INSERT INTO docs VALUES ('hello world'), ('other text');",
            )
            .unwrap();
        let backup = dir.path().join("b.sqlite");
        o.backup_to(&backup, |_, _| true).unwrap();
        drop(o);
        let mut e = engine(&dir.path().join("main.sqlite"));
        e.restore_from(&backup).unwrap();
        let hits: i64 = e
            .conn()
            .query_row(
                "SELECT count(*) FROM docs WHERE docs MATCH 'hello'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(hits, 1);
    }

    #[test]
    fn a_restore_that_does_not_fit_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("other.sqlite");
        let o = engine(&other);
        o.conn()
            .execute_batch("CREATE TABLE t (a, b, c); INSERT INTO t VALUES (1, 2, 3);")
            .unwrap();
        drop(o);
        let mut e = engine(&dir.path().join("main.sqlite"));
        e.conn()
            .execute_batch("CREATE TABLE t (a); INSERT INTO t VALUES (9);")
            .unwrap();
        assert!(e.restore_from(&other).is_err(), "the columns differ");
        let a: i64 = e
            .conn()
            .query_row("SELECT a FROM t", [], |r| r.get(0))
            .unwrap();
        assert_eq!(a, 9, "rolled back");
        assert!(e.conn().is_autocommit());
    }
}
