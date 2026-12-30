//! A statement that reads an open database file as data would drop DuckDB's lock on it, and another
//! program could then write to it (ADR-109 §3). Statements that name such a file are refused.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use common::{check, memory, profile, refusal, run};
use saveslot_core::{DuckDbOpenMode, ExecOptions, ExecResult, StatementOutcome, StreamEvent};
use saveslot_duckdb::Engine;
use tempfile::TempDir;

const HOLD_FILE: &str = env!("CARGO_BIN_EXE_hold_file");

/// Whether another program is kept from writing to `file`.
fn locked(file: &Path) -> bool {
    let out = Command::new(HOLD_FILE)
        .arg(file)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim() != "ok"
}

struct Fixture {
    /// Under the crate's folder, so that it can be named from the working folder too.
    dir: TempDir,
    /// The folder's absolute path, and its name as seen from the working folder.
    folder: String,
    name: String,
    file: PathBuf,
    engine: Engine,
}

/// The path as a person would write it: a canonical path on Windows starts `\\?\`.
fn written(path: &Path) -> String {
    let shown = path.display().to_string();
    match shown.strip_prefix(r"\\?\") {
        Some(plain) => plain.to_owned(),
        None => shown,
    }
}

/// A database with a table, open, and a CSV file beside it.
fn fixture() -> Fixture {
    let dir = tempfile::tempdir_in(".").unwrap();
    let real = PathBuf::from(written(&dir.path().canonicalize().unwrap()));
    let file = real.join("phase19.duckdb");
    std::fs::write(real.join("phase19.csv"), "i\n1\n").unwrap();
    let mut engine = Engine::open(&profile(&file, DuckDbOpenMode::Create)).unwrap();
    run(&mut engine, "CREATE TABLE phase19_t AS SELECT 1 AS i").unwrap();
    run(&mut engine, "CHECKPOINT").unwrap();
    Fixture {
        folder: real.display().to_string(),
        name: real.file_name().unwrap().to_string_lossy().into_owned(),
        dir,
        file,
        engine,
    }
}

fn assert_refused(engine: &mut Engine, sql: &str, file: &Path) {
    let (sqlstate, message) = refusal(engine, sql);
    assert_eq!(sqlstate, "55006", "{sql}: {message}");
    assert!(message.contains("has open"), "{message}");
    assert!(locked(file), "the lock is gone after {sql}");
}

#[test]
fn a_statement_that_would_read_the_open_file_is_refused_and_the_lock_holds() {
    let mut f = fixture();
    let file = f.file.clone();
    let (at, dir, name) = (file.display().to_string(), &f.folder, &f.name);
    let csv = format!("{dir}/phase19.csv");
    // Inside `E'…'` a backslash escapes, and a `file:` address starts its path with a slash.
    let slashed = at.replace('\\', "/");
    let addressed = if cfg!(windows) {
        format!("/{slashed}")
    } else {
        at.clone()
    };
    assert!(locked(&file));
    for sql in [
        format!("SELECT * FROM read_csv('{at}', ignore_errors=true)"),
        format!("SELECT content FROM read_blob('{at}')"),
        format!("SELECT * FROM read_json('{at}')"),
        format!("SELECT * FROM read_parquet('{at}')"),
        format!("SELECT * FROM read_text('{at}')"),
        format!("SELECT * FROM '{at}'"),
        format!("SELECT * FROM \"{at}\""),
        format!("COPY phase19_t FROM '{at}'"),
        format!("SELECT * FROM read_csv($${at}$$)"),
        format!("SELECT * FROM read_csv(E'{}')", slashed.replace('/', "\\/")),
        // Other ways of writing the same path.
        format!("SELECT * FROM read_csv('{name}/phase19.duckdb')"),
        format!("SELECT * FROM read_csv('./{name}/phase19.duckdb')"),
        format!("SELECT * FROM read_csv('{dir}/../{name}/phase19.duckdb')"),
        format!("SELECT * FROM read_csv('file:{addressed}')"),
        format!("SELECT * FROM read_csv('file://{addressed}')"),
        format!("SELECT * FROM read_csv('file://localhost{addressed}')"),
        format!("SELECT * FROM read_csv(['{csv}', '{at}'])"),
        // Patterns that take the file in.
        format!("SELECT * FROM read_csv('{dir}/*')"),
        format!("SELECT * FROM read_csv('{dir}/*.duckdb')"),
        format!("SELECT * FROM read_csv('{dir}/phase19.duckd?')"),
        format!("SELECT * FROM read_csv('{dir}/phase19.[d]uckdb')"),
        format!("SELECT * FROM read_csv('{dir}/**')"),
        format!("SELECT * FROM read_csv('{dir}/**/*.duckdb')"),
        format!(
            "SELECT * FROM read_csv('{dir}/../{}*/*.duckdb')",
            &name[..name.len() - 1]
        ),
        format!("SELECT * FROM read_csv('{name}/*')"),
        // Named now, read later.
        format!("PREPARE phase19_p AS SELECT * FROM read_csv('{at}')"),
        format!("SET VARIABLE phase19_f = '{at}'"),
    ] {
        assert_refused(&mut f.engine, &sql, &file);
    }
    if cfg!(windows) {
        for long in [
            format!(r"\\?\{at}"),
            format!(r"\\?\{dir}/*"),
            format!(r"\\?\{dir}\*.duckdb"),
        ] {
            let sql = format!("SELECT * FROM read_csv('{long}')");
            assert_refused(&mut f.engine, &sql, &file);
        }
    }
    run(&mut f.engine, &format!("SET file_search_path = '{dir}'")).unwrap();
    for sql in [
        "SELECT * FROM read_csv('phase19.duckdb')",
        "SELECT * FROM read_csv('phase19.d*')",
        "SELECT * FROM read_csv('*')",
    ] {
        assert_refused(&mut f.engine, sql, &file);
    }

    run(&mut f.engine, &format!("SET home_directory = '{dir}'")).unwrap();
    assert_refused(
        &mut f.engine,
        "SELECT * FROM read_csv('~/phase19.duckdb')",
        &file,
    );

    let mut reading = profile(&file, DuckDbOpenMode::ReadWrite);
    reading.read_only = true;
    let mut reader = Engine::open(&reading).unwrap();
    assert_refused(
        &mut reader,
        &format!("SELECT * FROM read_csv('{at}')"),
        &file,
    );
}

#[cfg(unix)]
#[test]
fn another_name_for_the_open_file_is_refused_too() {
    let mut f = fixture();
    let symlink = f.dir.path().join("phase19_symlink.csv");
    std::os::unix::fs::symlink(&f.file, &symlink).unwrap();
    let hard = f.dir.path().join("phase19_hard.csv");
    std::fs::hard_link(&f.file, &hard).unwrap();
    let folder = f.dir.path().join("phase19_folder");
    std::os::unix::fs::symlink(&f.folder, &folder).unwrap();
    for path in [
        symlink.display().to_string(),
        hard.display().to_string(),
        format!("{}/phase19.duckdb", folder.display()),
        format!("{}/*.duckdb", folder.display()),
    ] {
        let sql = format!("SELECT * FROM read_csv('{path}')");
        assert_refused(&mut f.engine, &sql, &f.file);
    }
}

#[test]
fn another_open_database_and_an_attached_one_are_guarded_too() {
    let ours = fixture();
    let attached = ours.dir.path().join("phase19_attached.duckdb");
    let mut other = Engine::open(&memory()).unwrap();
    // A second database of the process reading the first one's file.
    assert_refused(
        &mut other,
        &format!("SELECT * FROM read_csv('{}')", ours.file.display()),
        &ours.file,
    );
    run(
        &mut other,
        &format!("ATTACH '{}' AS phase19_added", attached.display()),
    )
    .unwrap();
    let read = format!("SELECT * FROM read_csv('{}')", attached.display());
    assert_refused(&mut other, &read, &attached);
    // Detached, it is a file like any other.
    run(&mut other, "DETACH phase19_added").unwrap();
    run(&mut other, &read).ok();
    assert!(!matches!(
        run(&mut other, &read),
        Err(e) if e.to_string().contains("has open")
    ));
}

#[test]
fn files_beside_the_database_can_still_be_read_and_written() {
    let mut f = fixture();
    let (dir, name) = (f.folder.clone(), f.name.clone());
    check(
        &mut f.engine,
        &format!("(SELECT count(*) FROM read_csv('{dir}/phase19.csv')) = 1"),
    );
    for sql in [
        format!("SELECT * FROM read_csv('{dir}/phase19.csv')"),
        format!("SELECT * FROM '{dir}/*.csv'"),
        format!("SELECT * FROM '{name}/*.csv'"),
        format!("COPY phase19_t TO '{dir}/phase19_out.csv'"),
        format!("EXPORT DATABASE '{dir}/phase19_export'"),
        // Text that is no path of the database, or only its folder.
        format!("SELECT '{dir}', 'phase19', 'duckdb', '*', 'a?b', '[', '**', ''"),
        "SELECT * FROM phase19_t WHERE i::VARCHAR LIKE '%?*'".into(),
    ] {
        run(&mut f.engine, &sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
        assert!(locked(&f.file), "{sql}");
    }
}

#[test]
fn attaching_a_file_that_is_open_is_left_to_duckdb() {
    let ours = fixture();
    let other = ours
        .dir
        .path()
        .canonicalize()
        .unwrap()
        .join("phase19_other.duckdb");
    let mut with = memory();
    with.session.startup_script = format!(
        "ATTACH IF NOT EXISTS '{}' AS phase19_other",
        other.display()
    );
    // Every session of the database runs the script, the second on a file that is attached.
    let _first = Engine::open(&with).unwrap();
    let mut second = Engine::open(&with).unwrap();
    assert!(locked(&other));
    // Attaching an open file under another name is DuckDB's to refuse.
    for file in [&ours.file, &other] {
        let sql = format!("ATTACH '{}' AS phase19_again", file.display());
        let said = run(&mut second, &sql).err().map(|e| e.to_string());
        assert!(
            said.as_deref()
                .is_none_or(|said| !said.contains("has open")),
            "{said:?}"
        );
        assert!(locked(file), "the lock is gone after {sql}: {said:?}");
    }
}

#[test]
fn every_way_of_running_a_statement_is_guarded() {
    let mut f = fixture();
    let at = f.file.display().to_string();
    let sql = format!("SELECT * FROM read_csv('{at}')");
    let bound = "SELECT * FROM read_csv($1)";
    let binds = [at.clone()];
    let refused = |said: String| assert!(said.contains("has open"), "{said}");
    let failed = |result: ExecResult| match result.outcome {
        StatementOutcome::Error(e) => e.message,
        other => panic!("{other:?}"),
    };
    let options = ExecOptions::default();
    refused(f.engine.query(&sql, 1).unwrap_err().to_string());
    refused(
        f.engine
            .query_timeout(&sql, 1, None)
            .unwrap_err()
            .to_string(),
    );
    refused(
        f.engine
            .query_params(bound, &binds)
            .unwrap_err()
            .to_string(),
    );
    refused(failed(f.engine.execute(&sql, options)));
    let binds_or_null = [Some(at.clone())];
    refused(failed(f.engine.execute_bound(
        bound,
        &binds_or_null,
        options,
    )));
    for (sql, binds) in [(sql.as_str(), &[][..]), (bound, &binds[..])] {
        let mut said = Vec::new();
        f.engine.stream(sql, binds, 10, &mut |event| {
            match event {
                StreamEvent::Failed(e) => said.push(e.to_string()),
                other => panic!("{other:?}"),
            }
            true
        });
        refused(said.concat());
    }
    assert!(locked(&f.file));
}
