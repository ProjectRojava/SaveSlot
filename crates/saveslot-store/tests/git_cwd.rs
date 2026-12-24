//! In its own process: the test changes the current folder.

use std::fs;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

#[test]
fn the_folder_saveslot_was_started_in_does_not_change_the_status() {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .current_dir(&root)
            .output()
            .is_ok_and(|o| o.status.success())
    };
    if !git(&["init", "-q", "-b", "main"]) {
        eprintln!("skipped: no git");
        return;
    }
    fs::create_dir(root.join("sql")).unwrap();
    fs::write(root.join("sql/a.sql"), "SELECT 1;\n").unwrap();
    std::env::set_current_dir(root.join("sql")).unwrap();
    let status = saveslot_store::git_status(&root.join("sql"), &Arc::new(AtomicBool::new(false)))
        .unwrap()
        .unwrap();
    assert_eq!(status.files.len(), 1, "{:?}", status.files);
}
