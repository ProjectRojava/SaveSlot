//! Phase 13h: running a SQL file under each policy (16i: MySQL and MariaDB, where DDL commits by
//! itself and `DELIMITER` lines frame bodies). A single transaction rolls back when the script stops on an error; continuing in one
//! transaction keeps the statements that worked. Tables are `phase13h_*`, dropped at the end.

use std::io::Write as _;
use std::path::Path;

use saveslot_conformance::{MYSQL_FAMILY, Target, block_on, exec, ok, targets, targets_skipping};
use saveslot_core::{Capabilities, StatementOutcome};
use saveslot_pg::SessionHandle;
use saveslot_transfer::script::{ScriptControl, ScriptOptions, ScriptSummary, run_script};

fn count(t: &Target, s: &SessionHandle, table: &str) -> Option<String> {
    let r = exec(s, &format!("SELECT count(*) FROM {table}"));
    match r.outcome {
        StatementOutcome::Rows(rs) => rs.rows[0][0].as_str().map(str::to_owned),
        StatementOutcome::Error(_) => None,
        other => panic!("{}: {other:?}", t.name()),
    }
}

fn script(dir: &Path, name: &str, table: &str, bad: bool) -> std::path::PathBuf {
    let path = dir.join(name);
    let mut f = std::fs::File::create(&path).unwrap();
    writeln!(f, "-- a test script; with a semicolon in a comment").unwrap();
    writeln!(f, "CREATE TABLE {table} (id int PRIMARY KEY, v text);").unwrap();
    writeln!(
        f,
        "INSERT INTO {table} VALUES (1, 'one; two'), (2, 'it''s');"
    )
    .unwrap();
    writeln!(f, "\\echo psql only").unwrap();
    if bad {
        writeln!(f, "INSERT INTO {table} VALUES (1, 'duplicate');").unwrap();
    }
    writeln!(f, "INSERT INTO {table} VALUES (3, 'three');").unwrap();
    path
}

fn run(
    s: &SessionHandle,
    path: &Path,
    stop_on_error: bool,
    single_transaction: bool,
) -> (ScriptSummary, Vec<String>) {
    let control = ScriptControl::default();
    let summary = block_on(run_script(
        s,
        path,
        ScriptOptions {
            stop_on_error,
            single_transaction,
        },
        &control,
    ))
    .unwrap();
    (summary, control.take_log())
}

#[test]
fn stop_continue_and_single_transaction_on_every_engine() {
    for t in targets_skipping(
        &MYSQL_FAMILY,
        "their DDL commits by itself; the MySQL test below covers them",
    ) {
        let s = t.connect();
        let dir = tempfile::tempdir().unwrap();
        let table = "phase13h_script";
        let drop = format!("DROP TABLE IF EXISTS {table}");
        let name = t.name();

        // Stop, statement by statement: what ran before the error stays.
        ok(&t, &exec(&s, &drop), &drop);
        let path = script(dir.path(), "a.sql", table, true);
        let (sum, log) = run(&s, &path, true, false);
        let stopped = sum.stopped_at.clone().expect("stopped");
        assert_eq!((stopped.statement, stopped.line), (4, 5), "{name}: {log:?}");
        assert_eq!((sum.succeeded, sum.skipped), (2, 1), "{name}");
        assert!(
            log.iter()
                .any(|l| l.contains("skipped the psql command \\echo")),
            "{name}"
        );
        assert_eq!(count(&t, &s, table).as_deref(), Some("2"), "{name}");

        // Stop in a single transaction: nothing stays, not even the table.
        ok(&t, &exec(&s, &drop), &drop);
        let (sum, _) = run(&s, &path, true, true);
        assert!(sum.rolled_back, "{name}");
        assert_eq!(
            count(&t, &s, table),
            None,
            "{name}: the CREATE was rolled back"
        );

        // Continue in a single transaction: the bad statement alone is undone. That takes a
        // savepoint; without one the run does not start.
        if s.info().capabilities.contains(Capabilities::SAVEPOINTS) {
            let (sum, log) = run(&s, &path, false, true);
            assert_eq!((sum.succeeded, sum.failed), (3, 1), "{name}: {log:?}");
            assert!(sum.failures[0].message.contains("SQLSTATE"), "{name}");
            assert_eq!(count(&t, &s, table).as_deref(), Some("3"), "{name}");
        } else {
            let options = ScriptOptions {
                stop_on_error: false,
                single_transaction: true,
            };
            let refused = block_on(run_script(&s, &path, options, &ScriptControl::default()))
                .expect_err("no savepoints");
            assert!(
                refused.to_string().contains("has no savepoints"),
                "{name}: {refused}"
            );
            assert_eq!(count(&t, &s, table), None, "{name}: nothing ran");
        }

        // Continue without a transaction.
        ok(&t, &exec(&s, &drop), &drop);
        let (sum, _) = run(&s, &path, false, false);
        assert_eq!((sum.succeeded, sum.failed), (3, 1), "{name}");
        assert_eq!(count(&t, &s, table).as_deref(), Some("3"), "{name}");

        // A clean script commits.
        ok(&t, &exec(&s, &drop), &drop);
        let good = script(dir.path(), "b.sql", table, false);
        let (sum, _) = run(&s, &good, true, true);
        assert_eq!(
            (sum.succeeded, sum.failed, sum.rolled_back),
            (3, 0, false),
            "{name}"
        );
        assert_eq!(count(&t, &s, table).as_deref(), Some("3"), "{name}");
        ok(&t, &exec(&s, &drop), &drop);
    }
}

#[test]
fn a_script_cannot_run_on_a_read_only_connection() {
    for t in targets() {
        // The writable connection creates the SQLite file the read-only one opens.
        let rw = t.connect();
        let ro = t.connect_read_only();
        let dir = tempfile::tempdir().unwrap();
        let path = script(dir.path(), "c.sql", "phase13h_never", false);
        let r = block_on(run_script(
            &ro,
            &path,
            ScriptOptions {
                stop_on_error: true,
                single_transaction: false,
            },
            &ScriptControl::default(),
        ));
        assert!(r.is_err(), "{}", t.name());
        assert_eq!(count(&t, &rw, "phase13h_never"), None, "{}", t.name());
    }
}

#[test]
fn on_mysql_and_mariadb_delimiters_frame_bodies_and_ddl_cannot_be_one_transaction() {
    for t in targets()
        .into_iter()
        .filter(|t| MYSQL_FAMILY.contains(&t.engine))
    {
        let s = t.connect();
        let name = t.name();
        let dir = tempfile::tempdir().unwrap();
        let table = "phase16i_script";
        let drop = format!("DROP TABLE IF EXISTS {table}, phase16i_script_other");
        ok(&t, &exec(&s, &drop), &drop);
        let file = |name: &str, text: String| {
            let path = dir.path().join(name);
            std::fs::write(&path, text).unwrap();
            path
        };

        // The `DELIMITER` lines are the client's: the trigger's body arrives whole.
        let trigger = file(
            "trigger.sql",
            format!(
                "CREATE TABLE {table} (id int PRIMARY KEY, v int);\nDELIMITER //\n\
                 CREATE TRIGGER phase16i_script_t BEFORE INSERT ON {table} FOR EACH ROW\n\
                 BEGIN\n  SET NEW.v = NEW.id * 10;\n  SET NEW.v = NEW.v + 1;\nEND//\n\
                 DELIMITER ;\nINSERT INTO {table} (id) VALUES (1);\n"
            ),
        );
        let (sum, log) = run(&s, &trigger, true, false);
        assert_eq!((sum.succeeded, sum.failed), (3, 0), "{name}: {log:?}");
        let v = format!("SELECT v FROM {table} WHERE id = 1");
        let r = exec(&s, &v);
        assert!(
            matches!(&r.outcome, StatementOutcome::Rows(rs) if rs.rows[0][0].as_str() == Some("11")),
            "{name}: {r:?}"
        );

        // Asked for one transaction, a script whose DDL would commit half of it does not start.
        let ddl = file(
            "ddl.sql",
            format!(
                "INSERT INTO {table} (id) VALUES (2);\n\n\
                 CREATE TABLE phase16i_script_other (id int);\n"
            ),
        );
        let e = block_on(run_script(
            &s,
            &ddl,
            ScriptOptions {
                stop_on_error: true,
                single_transaction: true,
            },
            &ScriptControl::default(),
        ))
        .expect_err("refused")
        .to_string();
        assert!(e.contains("statement 2 (line 3)"), "{name}: {e}");
        assert_eq!(count(&t, &s, table).as_deref(), Some("1"), "{name}");
        assert_eq!(count(&t, &s, "phase16i_script_other"), None, "{name}");

        // Rows alone are one transaction: all or nothing, or everything that worked.
        let rows = file(
            "rows.sql",
            format!(
                "INSERT INTO {table} (id) VALUES (2);\nINSERT INTO {table} (id) VALUES (1);\n\
                 INSERT INTO {table} (id) VALUES (3);\n"
            ),
        );
        let (sum, _) = run(&s, &rows, true, true);
        assert!(sum.rolled_back, "{name}");
        assert_eq!(count(&t, &s, table).as_deref(), Some("1"), "{name}");
        let (sum, log) = run(&s, &rows, false, true);
        assert_eq!((sum.succeeded, sum.failed), (2, 1), "{name}: {log:?}");
        assert_eq!(count(&t, &s, table).as_deref(), Some("3"), "{name}");
        ok(&t, &exec(&s, &drop), &drop);
    }
}
