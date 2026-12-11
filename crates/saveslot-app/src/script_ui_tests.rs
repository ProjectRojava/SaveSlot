//! Phase 13h UI tests: "Run SQL script…" runs a file as a background task with byte progress
//! and its failures in the log, on PostgreSQL, CockroachDB and SQLite, and refuses read-only
//! connections. The policies themselves are tested in `saveslot-transfer/tests/script_run.rs`.

use std::path::Path;

use gpui_kit::{AppContext as _, Entity, TestAppContext};
use saveslot_core::tasks::TaskState;
use saveslot_core::{ConnectionProfile, SqliteOpenMode, SqliteSettings};

use crate::copy_ui_tests::query_one;
use crate::script_dialog::{ScriptDialog, open_script_dialog, request_for};
use crate::task_manager::TaskManager;
use crate::ui_tests::{Connected, connect_profile, profile_from, wait_for};

fn open(cx: &mut TestAppContext, c: &Connected, file: &Path) -> Entity<ScriptDialog> {
    let db = c.conns.read_with(cx, |c, _| c.profile.database.clone());
    let req = cx.read(|cx| request_for(&c.conns, &db, cx));
    let d = cx
        .update_window(c.window, |_, w, cx| open_script_dialog(req, w, cx))
        .unwrap();
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.set_path(file, w, cx))
    })
    .unwrap();
    d
}

/// Run the dialog's job; the task's end state, log and progress.
fn run(
    cx: &mut TestAppContext,
    c: &Connected,
    d: &Entity<ScriptDialog>,
) -> (TaskState, Vec<String>, u64, Option<u64>) {
    let id = cx
        .update_window(c.window, |_, _, cx| d.update(cx, |d, cx| d.start(cx)))
        .unwrap()
        .expect("the script is set up");
    let m = cx.update(TaskManager::global);
    wait_for(cx, "script finished", |cx| {
        m.read_with(cx, |m, _| {
            m.tasks().iter().any(|t| t.id == id && !t.state.is_active())
        })
    });
    m.read_with(cx, |m, _| {
        let t = m.tasks().iter().find(|t| t.id == id).unwrap();
        (
            t.state.clone(),
            t.log.clone(),
            t.progress.done,
            t.progress.total,
        )
    })
}

fn write_script(dir: &Path, table: &str, bad: bool) -> std::path::PathBuf {
    let mut text = format!(
        "DROP TABLE IF EXISTS {table};\nCREATE TABLE {table} (id int PRIMARY KEY);\n\
         INSERT INTO {table} VALUES (1), (2);\n"
    );
    if bad {
        text.push_str(&format!("INSERT INTO {table} VALUES (1);\n"));
    }
    text.push_str(&format!("INSERT INTO {table} VALUES (3);\n"));
    let path = dir.join(format!("{table}.sql"));
    std::fs::write(&path, text).unwrap();
    path
}

fn sqlite(dir: &Path) -> ConnectionProfile {
    let mut s = SqliteSettings::new(dir.join("script.sqlite"));
    s.open_mode = SqliteOpenMode::Create;
    ConnectionProfile::sqlite("phase13h lite", s)
}

#[gpui_kit::test]
fn a_script_runs_in_the_background_with_progress_on_every_engine(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut targets: Vec<(ConnectionProfile, Option<saveslot_core::Secret>)> =
        ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"]
            .into_iter()
            .filter_map(profile_from)
            .collect();
    targets.push((sqlite(dir.path()), None));
    for (profile, pw) in targets {
        let c = connect_profile(cx, profile.clone(), pw.clone(), |_| {});
        let name = profile.name.clone();
        let table = "phase13h_ui";
        // Continue: the duplicate is logged, the rest is kept.
        let file = write_script(dir.path(), table, true);
        let d = open(cx, &c, &file);
        d.update(cx, |d, _| d.set_options_for_test(false, false));
        let (state, log, done, total) = run(cx, &c, &d);
        assert_eq!(state, TaskState::Done, "{name}: {log:?}");
        assert!(
            log.iter().any(|l| l.contains("statement 4 (line 4)")),
            "{name}: {log:?}"
        );
        let size = std::fs::metadata(&file).unwrap().len();
        assert_eq!(total, Some(size), "{name}");
        assert!(done > 0 && done <= size, "{name}: {done} of {size}");
        let count = query_one(
            cx,
            profile.clone(),
            pw.clone(),
            &format!("SELECT count(*) FROM {table}"),
        );
        assert_eq!(count.as_deref(), Some("3"), "{name}");
        // Stop in a single transaction: a failed task, and the table as it was before.
        let d = open(cx, &c, &file);
        d.update(cx, |d, _| d.set_options_for_test(true, true));
        let (state, _, _, _) = run(cx, &c, &d);
        match state {
            TaskState::Failed(m) => assert!(m.contains("rolled back"), "{name}: {m}"),
            other => panic!("{name}: {other:?}"),
        }
        let count = query_one(
            cx,
            profile.clone(),
            pw.clone(),
            &format!("SELECT count(*) FROM {table}"),
        );
        assert_eq!(
            count.as_deref(),
            Some("3"),
            "{name}: the DROP was rolled back too"
        );
        query_one(cx, profile, pw, &format!("DROP TABLE {table}"));
    }
}

#[gpui_kit::test]
fn a_read_only_connection_refuses_a_script(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut s = SqliteSettings::new(dir.path().join("ro.sqlite"));
    s.open_mode = SqliteOpenMode::ReadWrite;
    std::fs::write(dir.path().join("ro.sqlite"), b"").unwrap();
    let mut p = ConnectionProfile::sqlite("phase13h ro", s);
    p.read_only = true;
    let c = connect_profile(cx, p, None, |_| {});
    let file = write_script(dir.path(), "phase13h_never", false);
    let d = open(cx, &c, &file);
    let err = cx.read(|cx| d.read(cx).job(cx).err()).unwrap_or_default();
    assert!(err.contains("read-only"), "{err}");
}
