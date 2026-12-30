//! One open database per file (ADR-109 §3): sessions share it, and another program stays out for
//! as long as any of them is open.

use std::io::{BufRead as _, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

use saveslot_core::{ConnectionProfile, CoreError, DuckDbOpenMode, DuckDbSettings};
use saveslot_duckdb::registry::{self, Lease};

const HOLD_FILE: &str = env!("CARGO_BIN_EXE_hold_file");

fn profile(path: impl AsRef<Path>, mode: DuckDbOpenMode) -> ConnectionProfile {
    let mut settings = DuckDbSettings::new(path.as_ref());
    settings.open_mode = mode;
    ConnectionProfile::duckdb("phase19", settings)
}

fn open(path: impl AsRef<Path>, mode: DuckDbOpenMode) -> Result<Lease, CoreError> {
    registry::open(&profile(path, mode))
}

/// A file with a `phase19_t` table holding one row, open in no session.
fn created(dir: &Path) -> std::path::PathBuf {
    let path = dir.join("sales.duckdb");
    let session = open(&path, DuckDbOpenMode::Create).unwrap();
    run(
        &session,
        "CREATE TABLE phase19_t(a INTEGER); INSERT INTO phase19_t VALUES (1)",
    );
    path
}

fn run(session: &Lease, sql: &str) {
    session.connection().execute_batch(sql).unwrap();
}

fn rows(session: &Lease) -> i64 {
    session
        .connection()
        .query_row("SELECT count(*) FROM phase19_t", [], |r| r.get(0))
        .unwrap()
}

fn refusal(result: Result<Lease, CoreError>) -> String {
    result.err().expect("refused").to_string()
}

/// What another program gets when it opens `path` for writing: `ok`, or DuckDB's refusal.
fn other_program(path: &Path) -> String {
    let out = Command::new(HOLD_FILE)
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// Another program that keeps `path` open until it is dropped.
struct Holder(Child);

impl Holder {
    fn new(path: &Path, mode: &str) -> Self {
        let mut child = Command::new(HOLD_FILE)
            .arg(path)
            .arg(mode)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut answer = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut answer)
            .unwrap();
        let holder = Self(child);
        assert_eq!(answer.trim(), "ok");
        holder
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

#[test]
fn two_sessions_of_one_file_share_a_database_and_see_each_others_commits() {
    let dir = tempfile::tempdir().unwrap();
    let path = created(dir.path());
    let a = open(&path, DuckDbOpenMode::ReadWrite).unwrap();
    let b = open(&path, DuckDbOpenMode::ReadWrite).unwrap();
    run(&a, "INSERT INTO phase19_t VALUES (2)");
    assert_eq!(rows(&b), 2);
    run(&b, "INSERT INTO phase19_t VALUES (3)");
    assert_eq!(rows(&a), 3);
}

#[cfg(unix)]
#[test]
fn a_symlink_and_a_relative_path_reach_the_same_database() {
    // Inside the working folder, so that the path to it is relative.
    let dir = tempfile::tempdir_in(".").unwrap();
    let relative = Path::new(dir.path().file_name().unwrap());
    let relative = created(relative);
    assert!(relative.is_relative());
    let absolute = std::fs::canonicalize(&relative).unwrap();
    let link = dir.path().join("link.duckdb");
    std::os::unix::fs::symlink(&absolute, &link).unwrap();
    let second_name = dir.path().join("second.duckdb");
    std::fs::hard_link(&absolute, &second_name).unwrap();

    let a = open(&relative, DuckDbOpenMode::ReadWrite).unwrap();
    let others =
        [&link, &second_name, &absolute].map(|p| open(p, DuckDbOpenMode::ReadWrite).unwrap());
    run(&a, "INSERT INTO phase19_t VALUES (2)");
    for b in &others {
        assert_eq!(rows(b), 2);
    }
    drop(others);
    assert!(other_program(&absolute).contains("Conflicting lock"));
}

#[test]
fn another_program_cannot_open_the_file_for_writing_while_any_session_is_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = created(dir.path());
    let a = open(&path, DuckDbOpenMode::ReadWrite).unwrap();
    let b = open(&path, DuckDbOpenMode::ReadWrite).unwrap();
    drop(a);
    assert_ne!(other_program(&path), "ok");
    assert_eq!(rows(&b), 1);
    drop(b);
    assert_eq!(other_program(&path), "ok");
}

#[test]
fn the_lock_survives_opening_and_closing_a_second_session() {
    let dir = tempfile::tempdir().unwrap();
    let path = created(dir.path());
    let _a = open(&path, DuckDbOpenMode::ReadWrite).unwrap();
    drop(open(&path, DuckDbOpenMode::ReadWrite).unwrap());
    assert_ne!(other_program(&path), "ok");
}

#[test]
fn a_file_held_by_another_program_is_refused_with_a_message_that_names_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = created(dir.path());
    let shown = path.display().to_string();

    let writer = Holder::new(&path, "write");
    let message = refusal(open(&path, DuckDbOpenMode::ReadWrite));
    let holder = format!("process {}", writer.0.id());
    assert!(
        message.contains(&format!("{shown} is open in another program ("))
            && message.contains("hold_file")
            && message.contains(&holder),
        "{message}"
    );
    // Reading is refused too while the other one writes, so it is not advised.
    assert!(message.ends_with("Close it there."), "{message}");
    drop(writer);

    let _reader = Holder::new(&path, "read");
    let message = refusal(open(&path, DuckDbOpenMode::ReadWrite));
    // SaveSlot advises it only when DuckDB says reading would work, which it does not on Windows.
    let advice = if cfg!(windows) {
        "Close it there."
    } else {
        "Close it there, or open the file read-only."
    };
    assert!(message.ends_with(advice), "{message}");
    let session = open(&path, DuckDbOpenMode::ReadOnly).unwrap();
    assert_eq!(rows(&session), 1);
}

#[test]
fn an_in_memory_database_lives_until_its_last_session_closes() {
    let p = ConnectionProfile::duckdb("phase19", DuckDbSettings::in_memory());
    let a = registry::open(&p).unwrap();
    run(&a, "CREATE TABLE phase19_t(a INTEGER)");
    let b = registry::open(&p).unwrap();
    drop(a);
    assert_eq!(rows(&b), 0);

    // Another profile has a database of its own.
    let other = ConnectionProfile::duckdb("phase19", DuckDbSettings::in_memory());
    let other = registry::open(&other).unwrap();
    assert!(
        other
            .connection()
            .prepare("SELECT * FROM phase19_t")
            .is_err()
    );

    drop(b);
    let c = registry::open(&p).unwrap();
    assert!(c.connection().prepare("SELECT * FROM phase19_t").is_err());
}

#[test]
fn closing_and_opening_from_many_threads_never_makes_two_databases() {
    const THREADS: i64 = 8;
    const TIMES: i64 = 25;
    let dir = tempfile::tempdir().unwrap();
    let path = created(dir.path());
    // The sessions that are open now. An attached database in memory belongs to one database, so
    // a session that misses another one's row there has a second database of the same file.
    let live = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for thread in 0..THREADS {
            let (live, path) = (&live, &path);
            scope.spawn(move || {
                for time in 0..TIMES {
                    let me = thread * TIMES + time;
                    let session = open(path, DuckDbOpenMode::ReadWrite).unwrap();
                    {
                        let mut live = live.lock().unwrap();
                        run(
                            &session,
                            "ATTACH IF NOT EXISTS ':memory:' AS phase19_marks;
                             CREATE TABLE IF NOT EXISTS phase19_marks.main.seen(who BIGINT)",
                        );
                        for other in live.iter() {
                            let sql = format!(
                                "SELECT count(*) FROM phase19_marks.main.seen WHERE who = {other}"
                            );
                            let found: i64 = session
                                .connection()
                                .query_row(&sql, [], |r| r.get(0))
                                .unwrap();
                            assert_eq!(found, 1, "two databases of one file");
                        }
                        run(
                            &session,
                            &format!("INSERT INTO phase19_marks.main.seen VALUES ({me})"),
                        );
                        run(&session, "INSERT INTO phase19_t VALUES (2)");
                        live.push(me);
                    }
                    // Long enough for others to open while it is here.
                    std::thread::sleep(std::time::Duration::from_millis(1));
                    // Given up and opened again by the others while this one closes.
                    live.lock().unwrap().retain(|other| *other != me);
                    drop(session);
                }
            });
        }
    });
    let session = open(&path, DuckDbOpenMode::ReadWrite).unwrap();
    assert_eq!(rows(&session), 1 + THREADS * TIMES);
    drop(session);
    assert_eq!(other_program(&path), "ok");
}

#[test]
fn a_file_that_is_not_duckdb_is_refused_at_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.duckdb");
    std::fs::write(&path, "only some text, long enough for DuckDB to read it").unwrap();
    let message = refusal(open(&path, DuckDbOpenMode::ReadWrite));
    assert!(
        message.contains("notes.duckdb") && message.contains("not a valid DuckDB database file"),
        "{message}"
    );
    // Nothing of the failed attempt is kept.
    std::fs::remove_file(&path).unwrap();
    open(&path, DuckDbOpenMode::Create).unwrap();
}

#[test]
fn a_missing_file_is_created_only_when_the_profile_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("typo.duckdb");
    for mode in [DuckDbOpenMode::ReadWrite, DuckDbOpenMode::ReadOnly] {
        let message = refusal(open(&path, mode));
        assert!(message.contains("database file not found"), "{message}");
        assert!(!path.exists());
    }
    let message = refusal(open(
        dir.path().join("no/such.duckdb"),
        DuckDbOpenMode::Create,
    ));
    assert!(message.contains("folder"), "{message}");
}

#[test]
fn writing_to_a_file_that_is_open_read_only_here_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = created(dir.path());
    let reader = open(&path, DuckDbOpenMode::ReadOnly).unwrap();
    assert!(reader.is_read_only());
    let message = refusal(open(&path, DuckDbOpenMode::ReadWrite));
    assert!(
        message.ends_with(&format!(
            "{} is open read-only in SaveSlot. Disconnect it first, then connect for writing.",
            path.display()
        )),
        "{message}"
    );
    drop(reader);
    let writer = open(&path, DuckDbOpenMode::ReadWrite).unwrap();
    // A read-only session joins the database that is open for writing.
    assert!(
        !open(&path, DuckDbOpenMode::ReadOnly)
            .unwrap()
            .is_read_only()
    );
    assert!(!writer.is_read_only());
}

#[cfg(unix)]
#[test]
fn a_file_replaced_on_disk_while_open_is_not_joined() {
    let dir = tempfile::tempdir().unwrap();
    let path = created(dir.path());
    let new = dir.path().join("new.duckdb");
    open(&new, DuckDbOpenMode::Create).unwrap();
    let old = open(&path, DuckDbOpenMode::ReadWrite).unwrap();
    std::fs::rename(&new, &path).unwrap();
    let message = refusal(open(&path, DuckDbOpenMode::ReadWrite));
    assert!(
        message.contains("was replaced or removed on disk"),
        "{message}"
    );
    drop(old);
    open(&path, DuckDbOpenMode::ReadWrite).unwrap();
}
