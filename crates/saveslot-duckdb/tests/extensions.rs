//! DuckDB never downloads or loads code (ADR-109 §6). The checks go both ways round: through the
//! engine, which refuses by name, and past it, where only DuckDB's settings stand.

mod common;

use std::path::Path;

use common::{check, memory, refusal};
use saveslot_duckdb::{Engine, registry};

const CHILD: &str = "SAVESLOT_PHASE19_CHILD";

/// Runs the named test again with a home folder of its own, and returns what that folder holds.
fn with_own_home(test: &str) -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    let run = std::process::Command::new(std::env::current_exe().unwrap())
        .args([test, "--exact", "--nocapture"])
        .env(CHILD, "1")
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&run.stdout);
    assert!(
        run.status.success() && said.contains("1 passed"),
        "{said}\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    home
}

fn files_under(folder: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.path() {
            path if path.is_dir() => files_under(&path),
            _ => 1,
        })
        .sum()
}

#[test]
fn duckdb_never_installs_or_loads_an_extension() {
    if std::env::var_os(CHILD).is_none() {
        let home = with_own_home("duckdb_never_installs_or_loads_an_extension");
        assert_eq!(files_under(&home.path().join(".duckdb")), 0);
        return;
    }
    let ours = memory();
    let mut engine = Engine::open(&ours).unwrap();
    for sql in [
        "INSTALL httpfs",
        "force install httpfs",
        "INSTALL httpfs FROM 'http://localhost:1'",
        "/* first */ LOAD httpfs",
        "update extensions",
        "CREATE EXTENSION REPOSITORY phase19 'http://localhost:1'",
    ] {
        let (sqlstate, message) = refusal(&mut engine, sql);
        assert_eq!(sqlstate, "0A000", "{sql}: {message}");
        assert!(
            message.starts_with("SaveSlot does not let DuckDB"),
            "{message}"
        );
    }
    assert!(
        engine
            .run("SET autoinstall_known_extensions = true")
            .is_err()
    );
    check(
        &mut engine,
        "NOT current_setting('autoinstall_known_extensions')",
    );
    let (_, message) = refusal(&mut engine, "SELECT * FROM read_xlsx('phase19.xlsx')");
    assert!(message.contains("excel"), "{message}");
    let home = std::env::var("HOME").unwrap();
    assert!(!Path::new(&home).join(".duckdb/extensions").exists());

    // Past the engine's refusal by name. Only local addresses, in case a setting is missing.
    // DuckDB makes the empty extension folder before it refuses; nothing goes into it.
    let lease = registry::open(&ours).unwrap();
    for sql in [
        "INSTALL httpfs FROM 'http://localhost:1'",
        "FORCE INSTALL httpfs FROM 'http://localhost:1'",
        "LOAD httpfs",
    ] {
        let said = lease
            .connection()
            .execute_batch(sql)
            .unwrap_err()
            .to_string();
        assert!(
            said.contains("disabled") || said.contains("Permission"),
            "{sql}: {said}"
        );
    }
}

#[test]
fn a_url_is_never_fetched() {
    let mut engine = Engine::open(&memory()).unwrap();
    for sql in [
        "SELECT * FROM read_csv('https://example.invalid/a.csv')",
        "SELECT * FROM 'http://localhost:1/a.parquet'",
        "ATTACH 'https://example.invalid/phase19.duckdb'",
    ] {
        assert!(engine.run(sql).is_err(), "{sql}");
    }
}

#[test]
fn the_lock_down_cannot_be_undone() {
    let ours = memory();
    let _first = Engine::open(&ours).unwrap();
    // Another session, and past the engine: the settings belong to the database.
    let lease = registry::open(&ours).unwrap();
    for sql in [
        "SET enable_external_access = true",
        "RESET enable_external_access",
        "SET autoinstall_known_extensions = true",
        "SET autoload_known_extensions = true",
        "SET allow_community_extensions = true",
        "SET custom_extension_repository = 'http://localhost:1'",
        "SET allowed_configs = ['enable_external_access']",
        "SET allowed_directories = ['https://']",
        "SET lock_configuration = false",
    ] {
        assert!(lease.connection().execute_batch(sql).is_err(), "{sql}");
    }
    let mut engine = Engine::open(&ours).unwrap();
    check(&mut engine, "NOT current_setting('enable_external_access')");
    check(
        &mut engine,
        "NOT current_setting('autoload_known_extensions')",
    );
}

#[test]
fn local_files_can_still_be_read_and_written() {
    let dir = tempfile::tempdir().unwrap();
    let at = |name: &str| dir.path().join(name).display().to_string();
    let mut engine = Engine::open(&memory()).unwrap();
    engine
        .run("CREATE TABLE phase19_t AS SELECT i FROM range(10) r(i)")
        .unwrap();
    for (file, read) in [
        ("phase19.csv", "read_csv"),
        ("phase19.parquet", "read_parquet"),
        ("phase19.json", "read_json"),
    ] {
        engine
            .run(&format!("COPY phase19_t TO '{}'", at(file)))
            .unwrap();
        check(
            &mut engine,
            &format!("(SELECT count(*) FROM {read}('{}')) = 10", at(file)),
        );
    }
    // A path beside the program's working folder.
    check(
        &mut engine,
        "(SELECT count(*) FROM read_text('Cargo.toml')) = 1",
    );
}

#[test]
fn ordinary_settings_can_still_be_changed() {
    let mut engine = Engine::open(&memory()).unwrap();
    for sql in [
        "SET threads = 2",
        "SET TimeZone = 'Europe/Paris'",
        "SET memory_limit = '1GB'",
        "SET search_path = 'main'",
    ] {
        engine.run(sql).unwrap();
    }
    check(&mut engine, "current_setting('TimeZone') = 'Europe/Paris'");
}
