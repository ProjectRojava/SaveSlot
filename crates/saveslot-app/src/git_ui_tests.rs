//! Git in the app: colours and letters in Files, the margin, the diff with HEAD and the branch.
//! Repositories are made with the `git` program; without it these tests skip themselves.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use gpui_kit::TestAppContext;
use saveslot_core::text_diff::LineChange;
use saveslot_store::GitState;

use crate::actions::CompareWithHead;
use crate::files_ui_tests::files_app;
use crate::ui_tests::wait_for;

fn git(dir: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .current_dir(dir)
        .output()
        .is_ok_and(|o| o.status.success())
}

/// A workspace that is a repository with `a.sql` committed.
fn repo() -> Option<(tempfile::TempDir, PathBuf)> {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    if !git(&root, &["init", "-q", "-b", "main"]) {
        eprintln!("skipped: no git");
        return None;
    }
    fs::write(root.join("a.sql"), "SELECT 1;\nSELECT 2;\n").unwrap();
    assert!(git(&root, &["add", "-A"]));
    assert!(git(&root, &["commit", "-qm", "base"]));
    Some((dir, root))
}

#[gpui_kit::test]
fn changed_files_are_coloured_and_named(cx: &mut TestAppContext) {
    let Some((_dir, root)) = repo() else { return };
    fs::write(root.join("a.sql"), "SELECT 10;\n").unwrap();
    fs::write(root.join("new.sql"), "SELECT 3;\n").unwrap();
    let f = files_app(cx, Some(&root));
    let panel = f.panel.clone();
    wait_for(cx, "the status", |cx| {
        panel.read_with(cx, |p, cx| p.git_mark(&root.join("a.sql"), cx).is_some())
    });
    panel.read_with(cx, |p, cx| {
        assert_eq!(
            p.git_mark(&root.join("a.sql"), cx),
            Some(GitState::Modified)
        );
        assert_eq!(
            p.git_mark(&root.join("new.sql"), cx),
            Some(GitState::Untracked)
        );
        assert_eq!(p.git_mark(&root, cx), None);
    });
    assert_eq!(
        crate::files_panel::git_letter(GitState::Untracked),
        Some("U")
    );
    assert_eq!(crate::files_panel::git_letter(GitState::Ignored), None);
    // A commit made elsewhere is picked up.
    assert!(git(&root, &["add", "-A"]));
    assert!(git(&root, &["commit", "-qm", "two"]));
    wait_for(cx, "the new status", |cx| {
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        panel.read_with(cx, |p, cx| p.git_mark(&root.join("a.sql"), cx).is_none())
    });
}

#[gpui_kit::test]
fn markers_update_as_you_type(cx: &mut TestAppContext) {
    let Some((_dir, root)) = repo() else { return };
    let f = files_app(cx, Some(&root));
    let q = f.open_file(cx, &root.join("a.sql"));
    wait_for(cx, "the text at HEAD", |cx| {
        q.read_with(cx, |q, _| q.head_for_test().is_some())
    });
    assert!(q.read_with(cx, |q, cx| q.git_marks_for_test(cx)).is_empty());
    f.type_text(cx, &q, "SELECT 1;\nSELECT 20;\nSELECT 3;\n");
    cx.run_until_parked();
    assert_eq!(
        q.read_with(cx, |q, cx| q.git_marks_for_test(cx)),
        [(2, LineChange::Modified)]
    );
    f.type_text(cx, &q, "SELECT 1;\nSELECT 2;\nSELECT 3;\n");
    cx.run_until_parked();
    assert_eq!(
        q.read_with(cx, |q, cx| q.git_marks_for_test(cx)),
        [(3, LineChange::Added)]
    );
}

#[gpui_kit::test]
fn diff_with_head_opens(cx: &mut TestAppContext) {
    let Some((_dir, root)) = repo() else { return };
    fs::write(root.join("a.sql"), "SELECT 10;\n").unwrap();
    let f = files_app(cx, Some(&root));
    let q = f.open_file(cx, &root.join("a.sql"));
    wait_for(cx, "the text at HEAD", |cx| {
        q.read_with(cx, |q, _| q.head_for_test().is_some())
    });
    assert!(!f.dialog(cx));
    cx.dispatch_action(f.window, CompareWithHead);
    cx.run_until_parked();
    assert!(f.dialog(cx));
}

#[gpui_kit::test]
fn the_branch_is_in_the_status_bar(cx: &mut TestAppContext) {
    let Some((_dir, root)) = repo() else { return };
    let f = files_app(cx, Some(&root));
    let main = f.main.clone();
    wait_for(cx, "the branch", |cx| {
        main.read_with(cx, |m, cx| m.git_label(cx).is_some())
    });
    assert_eq!(
        main.read_with(cx, |m, cx| m.git_label(cx)),
        Some("main".into())
    );
}

#[gpui_kit::test]
fn an_unreadable_repository_shows_one_line_and_no_dialog(cx: &mut TestAppContext) {
    let Some((_dir, root)) = repo() else { return };
    fs::write(root.join(".git/index"), "not an index").unwrap();
    let f = files_app(cx, Some(&root));
    let main = f.main.clone();
    wait_for(cx, "the notice", |cx| {
        main.read_with(cx, |m, cx| m.git_label(cx).is_some())
    });
    assert_eq!(
        main.read_with(cx, |m, cx| m.git_label(cx)),
        Some("Git: not readable".into())
    );
    assert!(!f.dialog(cx));
    let q = f.open_file(cx, &root.join("a.sql"));
    cx.run_until_parked();
    assert!(q.read_with(cx, |q, cx| q.git_marks_for_test(cx)).is_empty());
}
