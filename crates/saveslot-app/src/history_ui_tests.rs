//! Local history in the app: when snapshots are taken, comparing and restoring them.

use std::fs;
use std::time::Duration;

use gpui_kit::{AppContext as _, Entity, TestAppContext};
use saveslot_pg::SessionHandle;
use saveslot_store::{HistorySnapshot, SnapshotReason};

use crate::files_ui_tests::{Files, files_app};
use crate::history_view::{HistoryView, file_key, history};
use crate::keymap_ui_tests::say_yes;
use crate::query_tab::{QueryTab, RunScope};
use crate::sidebar::SidebarEvent;
use crate::state::AppState;
use crate::ui_tests::wait_for;

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.sql"), "select 1;").unwrap();
    fs::create_dir(dir.path().join("sub")).unwrap();
    fs::write(dir.path().join("sub/q.sql"), "select 'q';\r\n").unwrap();
    dir
}

fn path(dir: &tempfile::TempDir, rel: &str) -> std::path::PathBuf {
    fs::canonicalize(dir.path()).unwrap().join(rel)
}

fn kept(cx: &mut TestAppContext, key: &str) -> Vec<(SnapshotReason, String)> {
    cx.update(|cx| {
        let h = history(cx);
        h.list(key)
            .into_iter()
            .map(|HistorySnapshot { id, reason, .. }| (reason, h.text(id).unwrap()))
            .collect()
    })
}

fn fake_session(cx: &mut TestAppContext, q: &Entity<QueryTab>) {
    let rt = cx.update(|cx| cx.global::<AppState>().runtime.clone());
    q.update(cx, |q, _| q.use_session_for_test(SessionHandle::fake(&rt)));
}

fn run(cx: &mut TestAppContext, f: &Files, q: &Entity<QueryTab>) {
    crate::query_ui_tests::run(cx, f.window, q, RunScope::All);
    crate::query_ui_tests::finished(cx, q);
}

fn show(cx: &mut TestAppContext, f: &Files, key: String) -> Entity<HistoryView> {
    let view = cx
        .update_window(f.window, |_, w, cx| {
            f.main.update(cx, |m, cx| m.show_history(key, w, cx))
        })
        .unwrap();
    cx.run_until_parked();
    view
}

fn restore(cx: &mut TestAppContext, view: &Entity<HistoryView>, id: i64) {
    view.update(cx, |v, cx| {
        v.select(id, cx);
        v.restore(cx);
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn save_run_and_outside_change_each_add_a_snapshot(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let a = path(&dir, "a.sql");
    let q = f.open_file(cx, &a);
    fake_session(cx, &q);
    f.type_text(cx, &q, "select 2;");
    cx.update_window(f.window, |_, w, cx| {
        q.update(cx, |q, cx| q.save_file(w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    f.type_text(cx, &q, "select 3;");
    run(cx, &f, &q);
    fs::write(&a, "select 4;").unwrap();
    for _ in 0..2 {
        cx.update_window(f.window, |_, w, cx| {
            q.update(cx, |q, cx| q.check_disk(w, cx))
        })
        .unwrap();
        cx.run_until_parked();
    }
    use SnapshotReason::*;
    assert_eq!(
        kept(cx, &file_key(&a)),
        [
            (External, "select 4;".to_string()),
            (Run, "select 3;".to_string()),
            (Save, "select 2;".to_string()),
            (External, "select 1;".to_string()),
        ]
    );
}

#[gpui_kit::test]
fn editing_adds_one_after_the_interval(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let a = path(&dir, "a.sql");
    let q = f.open_file(cx, &a);
    let pass = |cx: &mut TestAppContext, seconds: u64| {
        for _ in 0..seconds / 2 {
            cx.executor().advance_clock(Duration::from_secs(2));
            cx.run_until_parked();
        }
    };
    f.type_text(cx, &q, "select 2;");
    pass(cx, 120);
    assert_eq!(kept(cx, &file_key(&a)).len(), 1, "only what was opened");
    pass(cx, 200);
    let after = kept(cx, &file_key(&a));
    assert_eq!(
        after[0],
        (SnapshotReason::Interval, "select 2;".to_string())
    );
    pass(cx, 700);
    assert_eq!(
        kept(cx, &file_key(&a)).len(),
        after.len(),
        "nothing new typed"
    );
}

#[gpui_kit::test]
fn show_history_diffs_a_snapshot_against_the_text(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let a = path(&dir, "a.sql");
    let q = f.open_file(cx, &a);
    f.type_text(cx, &q, "select 2;");
    let view = show(cx, &f, file_key(&a));
    assert!(f.dialog(cx));
    wait_for(cx, "the comparison", |cx| {
        view.read_with(cx, |v, _| v.compared().is_some())
    });
    assert_eq!(
        view.read_with(cx, |v, _| v.compared()),
        Some(("select 1;".into(), "select 2;".into()))
    );
}

#[gpui_kit::test]
fn restoring_is_itself_a_snapshot(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let q_path = path(&dir, "sub/q.sql");
    let q = f.open_file(cx, &q_path);
    f.type_text(cx, &q, "select 'changed';\n");
    let view = show(cx, &f, file_key(&q_path));
    let first = view.read_with(cx, |v, _| v.entries().last().unwrap().id);
    restore(cx, &view, first);
    assert_eq!(fs::read(&q_path).unwrap(), b"select 'q';\r\n");
    assert_eq!(f.state(cx, &q), crate::query_tab::FileState::Clean);
    let texts = kept(cx, &file_key(&q_path));
    assert!(
        texts.contains(&(SnapshotReason::Restore, "select 'changed';\r\n".to_string())),
        "{texts:?}"
    );
}

#[gpui_kit::test]
fn a_deleted_file_can_be_restored_from_its_folder(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let q_path = path(&dir, "sub/q.sql");
    f.open_file(cx, &q_path);
    f.close_active(cx);
    fs::remove_dir_all(path(&dir, "sub")).unwrap();
    let view = show(cx, &f, file_key(&path(&dir, "sub")));
    let id = view.read_with(cx, |v, _| v.entries()[0].id);
    restore(cx, &view, id);
    assert_eq!(fs::read(&q_path).unwrap(), b"select 'q';\r\n");
    assert_eq!(f.tabs(cx), 1);
}

#[gpui_kit::test]
fn a_console_keeps_history_on_run_and_when_it_is_closed(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    cx.update_window(f.window, |_, w, cx| {
        f.main.update(cx, |m, cx| m.new_default_query_tab(w, cx))
    })
    .unwrap();
    let q = f.tab(cx);
    fake_session(cx, &q);
    f.type_text(cx, &q, "select 'run';");
    run(cx, &f, &q);
    let key = q.read_with(cx, |q, cx| q.history_key(cx)).unwrap();
    assert!(key.starts_with("console:"), "{key}");
    f.type_text(cx, &q, "select 'closing';");
    f.close_active(cx);
    say_yes(cx, f.window);
    assert_eq!(f.tabs(cx), 0);
    assert_eq!(
        kept(cx, &key),
        [
            (SnapshotReason::Manual, "select 'closing';".to_string()),
            (SnapshotReason::Run, "select 'run';".to_string()),
        ]
    );
}

#[gpui_kit::test]
fn a_migration_script_gets_a_labelled_snapshot(cx: &mut TestAppContext) {
    let dir = project();
    for (side, ddl) in [
        ("left", "CREATE TABLE t (id integer);"),
        ("right", "CREATE TABLE t (id integer, n integer);"),
    ] {
        fs::create_dir(dir.path().join(side)).unwrap();
        fs::write(dir.path().join(side).join("t.sql"), ddl).unwrap();
    }
    let target = path(&dir, "migration.sql");
    fs::write(&target, "-- the old script").unwrap();
    let f = files_app(cx, Some(dir.path()));
    let sidebar = f.main.read_with(cx, |m, _| m.sidebar.clone());
    let database = f
        .main
        .read_with(cx, |m, cx| m.conns.read(cx).primary_database());
    sidebar.update(cx, |_, cx| {
        cx.emit(SidebarEvent::CompareSchema {
            database,
            schema: "public".into(),
        })
    });
    cx.run_until_parked();
    let tab = f.main.read_with(cx, |m, _| {
        m.tabs
            .iter()
            .find_map(|t| match &t.view {
                crate::main_window::TabView::Compare(v) => Some(v.clone()),
                _ => None,
            })
            .expect("a compare tab")
    });
    tab.update(cx, |t, cx| {
        t.set_folder_for_test(0, &dir.path().join("left"), cx);
        t.set_folder_for_test(1, &dir.path().join("right"), cx);
        t.compare_for_test(cx);
    });
    wait_for(cx, "the comparison", |cx| {
        tab.read_with(cx, |t, _| t.result_for_test().is_some())
    });
    tab.update(cx, |t, cx| t.tick_all_for_test(cx));
    wait_for(cx, "a script", |cx| {
        tab.read_with(cx, |t, _| t.script_for_test().is_some())
    });
    tab.update(cx, |t, cx| t.save_to(target.clone(), cx));
    wait_for(cx, "the script file", |_| {
        fs::read_to_string(&target).is_ok_and(|s| s != "-- the old script")
    });
    let labelled = cx.update(|cx| history(cx).list(&file_key(&target)));
    assert_eq!(labelled.len(), 1);
    assert_eq!(labelled[0].reason, SnapshotReason::Migration);
    assert!(labelled[0].label.is_some());
}

#[gpui_kit::test]
fn reloading_from_disk_keeps_the_unsaved_text(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let a = path(&dir, "a.sql");
    let q = f.open_file(cx, &a);
    f.type_text(cx, &q, "select 'mine';");
    fs::write(&a, "select 'theirs';").unwrap();
    cx.update_window(f.window, |_, w, cx| {
        q.update(cx, |q, cx| q.reload_file(w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    wait_for(cx, "the reload", |cx| {
        q.read_with(cx, |q, cx| q.draft_text(cx).0 == "select 'theirs';")
    });
    let kept = kept(cx, &file_key(&a));
    assert!(kept.iter().any(|(_, t)| t == "select 'mine';"), "{kept:?}");
}

#[gpui_kit::test]
fn a_file_that_cannot_be_kept_is_not_restored_over(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let a = path(&dir, "a.sql");
    f.open_file(cx, &a);
    f.close_active(cx);
    // Another tool rewrote it as UTF-16.
    let theirs = b"\xff\xfes\0e\0l\0".to_vec();
    fs::write(&a, &theirs).unwrap();
    let done = cx
        .update_window(f.window, |_, w, cx| {
            crate::history_view::write_back(&a, "select 1;", w, cx)
        })
        .unwrap();
    assert!(!done);
    assert_eq!(fs::read(&a).unwrap(), theirs);
}
