//! Phase 13g UI tests: the Back up and Restore dialogs find the tools, refuse what they must,
//! and hand the run to a background task whose log fills in. PostgreSQL needs
//! `SAVESLOT_TEST_PG_URL` and the client tools' folder in `SAVESLOT_TEST_PG_BIN` (it goes into
//! the "tools folder" setting); SQLite always runs. The tools' arguments and the password
//! handling are tested in `saveslot-core` and `saveslot-conformance`.

use std::path::PathBuf;

use gpui_kit::{AppContext as _, Entity, TestAppContext};
use saveslot_core::pg_tools::DumpFormat;
use saveslot_core::tasks::TaskState;
use saveslot_core::{ConnectionProfile, SqliteOpenMode, SqliteSettings};

use crate::data_ui_tests::run_sql;
use crate::dump_dialog::{DumpDialog, open_dump_dialog, request_for};
use crate::task_manager::TaskManager;
use crate::ui_tests::{Connected, connect_main_window_with, connect_profile, wait_for};

fn open(cx: &mut TestAppContext, c: &Connected, restore: bool) -> Entity<DumpDialog> {
    let db = c.conns.read_with(cx, |c, _| c.profile.database.clone());
    let req = cx.read(|cx| request_for(&c.conns, &db, None, restore, cx));
    let d = cx
        .update_window(c.window, |_, w, cx| open_dump_dialog(req, w, cx))
        .unwrap();
    wait_for(cx, "tools found", |cx| {
        d.read_with(cx, |d, _| d.tools_ready_for_test())
    });
    d
}

fn set_path(cx: &mut TestAppContext, c: &Connected, d: &Entity<DumpDialog>, p: &std::path::Path) {
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| d.set_path(p, w, cx))
    })
    .unwrap();
    wait_for(cx, "file read", |cx| {
        d.read_with(cx, |d, _| d.tools_ready_for_test())
    });
}

/// Start the dialog's job and wait for its task; the end state and the log.
fn run(cx: &mut TestAppContext, c: &Connected, d: &Entity<DumpDialog>) -> (TaskState, Vec<String>) {
    let id = cx
        .update_window(c.window, |_, _, cx| d.update(cx, |d, cx| d.start(cx)))
        .unwrap()
        .expect("the job is set up");
    let m = cx.update(TaskManager::global);
    wait_for(cx, "task finished", |cx| {
        m.read_with(cx, |m, _| {
            m.tasks().iter().any(|t| t.id == id && !t.state.is_active())
        })
    });
    m.read_with(cx, |m, _| {
        let t = m.tasks().iter().find(|t| t.id == id).unwrap();
        (t.state.clone(), t.log.clone())
    })
}

fn job_error(cx: &mut TestAppContext, d: &Entity<DumpDialog>) -> String {
    cx.read(|cx| d.read(cx).job(cx).err()).unwrap_or_default()
}

#[gpui_kit::test]
fn a_dump_restores_selected_items_with_a_live_log(cx: &mut TestAppContext) {
    let Some(bin) = std::env::var_os("SAVESLOT_TEST_PG_BIN") else {
        return;
    };
    let var = "SAVESLOT_TEST_PG_URL";
    let Some(c) = connect_main_window_with(cx, var, |s| {
        s.advanced.pg_tools_dir = PathBuf::from(&bin).to_string_lossy().into_owned();
    }) else {
        return;
    };
    run_sql(cx, var, "drop table if exists phase13g_ui_a, phase13g_ui_b");
    run_sql(cx, var, "create table phase13g_ui_a (id int primary key)");
    run_sql(cx, var, "create table phase13g_ui_b (id int primary key)");
    run_sql(
        cx,
        var,
        "insert into phase13g_ui_a select generate_series(1, 500)",
    );
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("ui.dump");
    let d = open(cx, &c, false);
    set_path(cx, &c, &d, &file);
    // Only the two test tables, so the dump is small and the restore cannot touch anything else.
    cx.update_window(c.window, |_, w, cx| {
        d.update(cx, |d, cx| {
            d.set_tables_for_test("public.phase13g_ui_*", w, cx)
        })
    })
    .unwrap();
    d.update(cx, |d, _| d.set_format_for_test(DumpFormat::Custom));
    let (state, log) = run(cx, &c, &d);
    assert_eq!(state, TaskState::Done, "{log:?}");
    assert!(
        log.iter().any(|l| l.contains("phase13g_ui_a")),
        "the tool's output is the log: {log:?}"
    );
    // The same file cannot be overwritten.
    let again = open(cx, &c, false);
    set_path(cx, &c, &again, &file);
    assert!(job_error(cx, &again).contains("already exists"));

    run_sql(cx, var, "drop table phase13g_ui_a, phase13g_ui_b");
    let r = open(cx, &c, true);
    set_path(cx, &c, &r, &file);
    let toc = r.read_with(cx, |d, _| d.toc_for_test());
    let wanted: Vec<u32> = toc
        .iter()
        .filter(|i| i.name == "phase13g_ui_a")
        .map(|i| i.id)
        .collect();
    assert!(wanted.len() >= 2, "{toc:?}");
    r.update(cx, |d, _| d.select_only_for_test(&wanted));
    let (state, log) = run(cx, &c, &r);
    assert_eq!(state, TaskState::Done, "{log:?}");
    let (p, pw) = crate::ui_tests::profile_from(var).unwrap();
    let count = crate::copy_ui_tests::query_one(
        cx,
        p.clone(),
        pw.clone(),
        "select count(*)::text from phase13g_ui_a",
    );
    assert_eq!(count.as_deref(), Some("500"));
    let b = crate::copy_ui_tests::query_one(
        cx,
        p,
        pw,
        "select count(*)::text from pg_tables where tablename = 'phase13g_ui_b'",
    );
    assert_eq!(b.as_deref(), Some("0"), "not selected, not restored");
    run_sql(cx, var, "drop table if exists phase13g_ui_a, phase13g_ui_b");
}

#[gpui_kit::test]
fn a_restore_into_a_read_only_connection_is_refused(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut s = SqliteSettings::new(dir.path().join("ro.sqlite"));
    s.open_mode = SqliteOpenMode::ReadWrite;
    // An empty file is an empty database; a read-only connection cannot create one.
    std::fs::write(dir.path().join("ro.sqlite"), b"").unwrap();
    let mut p = ConnectionProfile::sqlite("phase13g ro", s);
    p.read_only = true;
    let c = connect_profile(cx, p, None, |_| {});
    let r = open(cx, &c, true);
    let backup = dir.path().join("b.sqlite");
    std::fs::write(&backup, b"").unwrap();
    set_path(cx, &c, &r, &backup);
    assert!(
        job_error(cx, &r).contains("read-only"),
        "{}",
        job_error(cx, &r)
    );
}

#[gpui_kit::test]
fn a_sqlite_database_backs_up_and_restores_after_confirmation(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut s = SqliteSettings::new(dir.path().join("main.sqlite"));
    s.open_mode = SqliteOpenMode::Create;
    let p = ConnectionProfile::sqlite("phase13g lite", s);
    let c = connect_profile(cx, p.clone(), None, |_| {});
    let one = |cx: &mut TestAppContext, sql: &str| {
        crate::copy_ui_tests::query_one(cx, p.clone(), None, sql)
    };
    one(cx, "create table phase13g_t (v text)");
    one(cx, "insert into phase13g_t values ('before')");
    let backup = dir.path().join("backup.sqlite");
    let d = open(cx, &c, false);
    set_path(cx, &c, &d, &backup);
    let (state, _) = run(cx, &c, &d);
    assert_eq!(state, TaskState::Done);
    assert!(backup.is_file());
    one(cx, "update phase13g_t set v = 'after'");
    let r = open(cx, &c, true);
    set_path(cx, &c, &r, &backup);
    assert!(
        job_error(cx, &r).contains("Confirm"),
        "a restore needs a confirmation"
    );
    r.update(cx, |d, _| d.set_replace_confirmed_for_test());
    let (state, log) = run(cx, &c, &r);
    assert_eq!(state, TaskState::Done, "{log:?}");
    assert_eq!(
        one(cx, "select v from phase13g_t").as_deref(),
        Some("before")
    );
}

#[gpui_kit::test]
fn a_tool_older_than_the_server_is_named_and_needs_a_confirmation(cx: &mut TestAppContext) {
    let Some(bin) = std::env::var_os("SAVESLOT_TEST_PG_BIN") else {
        return;
    };
    let Some(c) = connect_main_window_with(cx, "SAVESLOT_TEST_PG_URL", |s| {
        s.advanced.pg_tools_dir = PathBuf::from(&bin).to_string_lossy().into_owned();
    }) else {
        return;
    };
    let db = c.conns.read_with(cx, |c, _| c.profile.database.clone());
    let mut req = cx.read(|cx| request_for(&c.conns, &db, None, false, cx));
    // A server newer than any tool there is.
    req.server = Some(saveslot_core::pg_tools::Version {
        major: 99,
        minor: 0,
    });
    let d = cx
        .update_window(c.window, |_, w, cx| open_dump_dialog(req, w, cx))
        .unwrap();
    wait_for(cx, "tools found", |cx| {
        d.read_with(cx, |d, _| d.tools_ready_for_test())
    });
    let dir = tempfile::tempdir().unwrap();
    set_path(cx, &c, &d, &dir.path().join("x.dump"));
    let warning = d.read_with(cx, |d, _| d.tool_warning_for_test());
    assert!(
        warning
            .as_deref()
            .is_some_and(|w| w.contains("older than the server (99)")),
        "{warning:?}"
    );
    assert!(
        job_error(cx, &d).contains("confirm"),
        "{}",
        job_error(cx, &d)
    );
    d.update(cx, |d, _| d.confirm_old_tool_for_test());
    assert_eq!(job_error(cx, &d), "", "runs once confirmed");
}

/// MySQL and MariaDB (16i), with the client programs' folder in `SAVESLOT_TEST_MYSQL_BIN`
/// (`scripts/test-mysql-tools`).
#[gpui_kit::test]
fn mysql_dumps_a_table_and_restores_it_after_confirmation(cx: &mut TestAppContext) {
    let Some(bin) = std::env::var_os("SAVESLOT_TEST_MYSQL_BIN") else {
        return;
    };
    // A relative folder is relative to the main window.
    let bin = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(bin);
    for var in ["SAVESLOT_TEST_MYSQL_URL", "SAVESLOT_TEST_MARIADB_URL"] {
        let Some(c) = connect_main_window_with(cx, var, |s| {
            s.advanced.mysql_tools_dir = bin.to_string_lossy().into_owned();
        }) else {
            continue;
        };
        run_sql(cx, var, "drop table if exists phase16i_ui_t");
        run_sql(cx, var, "create table phase16i_ui_t (id int primary key)");
        run_sql(cx, var, "insert into phase16i_ui_t values (1), (2)");
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ui.sql");
        // The tree asks with its server node, as a right-click there would.
        let open = |cx: &mut TestAppContext, restore: bool| {
            let db = c.conns.read_with(cx, |c, _| c.primary_database());
            let req = cx.read(|cx| request_for(&c.conns, &db, None, restore, cx));
            let d = cx
                .update_window(c.window, |_, w, cx| open_dump_dialog(req, w, cx))
                .unwrap();
            wait_for(cx, "tools found", |cx| {
                d.read_with(cx, |d, _| d.tools_ready_for_test())
            });
            d
        };
        let d = open(cx, false);
        set_path(cx, &c, &d, &file);
        cx.update_window(c.window, |_, w, cx| {
            d.update(cx, |d, cx| d.set_tables_for_test("phase16i_ui_t", w, cx))
        })
        .unwrap();
        let (state, log) = run(cx, &c, &d);
        assert_eq!(state, TaskState::Done, "{var}: {log:?}");
        assert!(file.is_file(), "{var}");

        run_sql(cx, var, "drop table phase16i_ui_t");
        let r = open(cx, true);
        set_path(cx, &c, &r, &file);
        assert!(
            job_error(cx, &r).contains("Confirm"),
            "{var}: {}",
            job_error(cx, &r)
        );
        r.update(cx, |d, _| d.set_replace_confirmed_for_test());
        let (state, log) = run(cx, &c, &r);
        assert_eq!(state, TaskState::Done, "{var}: {log:?}");
        assert_eq!(
            crate::edit_ui_tests::db_rows(cx, var, "select count(*) from phase16i_ui_t")[0][0]
                .as_deref(),
            Some("2"),
            "{var}"
        );
        run_sql(cx, var, "drop table phase16i_ui_t");
    }
}
