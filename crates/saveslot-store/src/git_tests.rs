//! Fixtures are made with the `git` program; without it these tests skip themselves.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::SystemTime;

use crate::git::{GitState, GitStatus, Head, git_status, head_text};

/// `path` as the `git` program reads it: `fs::canonicalize` gives `\\?\C:\…` on Windows, which git
/// takes for the server `\\?\C` of an SSH address.
fn for_git(path: &Path) -> PathBuf {
    path.to_str()
        .and_then(|p| p.strip_prefix(r"\\?\"))
        .map_or_else(|| path.to_path_buf(), PathBuf::from)
}

fn git(dir: &Path, args: &[&str]) -> bool {
    let done = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "protocol.file.allow=always",
            "-c",
            "commit.gpgsign=false",
            // `git commit` starts maintenance in the background, which can still be removing its
            // lock file under `.git` after the commit has returned.
            "-c",
            "maintenance.auto=false",
        ])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .current_dir(for_git(dir))
        .output();
    match done {
        Ok(o) if o.status.success() => true,
        Ok(o) => {
            eprintln!("git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
            false
        }
        Err(e) => {
            eprintln!("git {args:?}: {e}");
            false
        }
    }
}

fn write(root: &Path, name: &str, text: &str) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A repository with one commit, or `None` without `git`.
fn repo() -> Option<(tempfile::TempDir, PathBuf)> {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    if !git(&root, &["init", "-q", "-b", "main"]) {
        eprintln!("skipped: no git");
        return None;
    }
    write(&root, ".gitignore", "*.log\n");
    write(&root, "a.sql", "SELECT 1;\n");
    write(&root, "b.sql", "SELECT 2;\n");
    write(&root, "sub/c.sql", "SELECT 3;\n");
    assert!(git(&root, &["add", "-A"]));
    assert!(git(&root, &["commit", "-qm", "base"]));
    Some((dir, root))
}

fn status(folder: &Path) -> GitStatus {
    git_status(folder, &Arc::new(AtomicBool::new(false)))
        .unwrap()
        .expect("a repository")
}

fn named(root: &Path, s: &GitStatus) -> BTreeMap<String, GitState> {
    s.files
        .iter()
        .map(|(p, s)| (p.strip_prefix(root).unwrap().display().to_string(), *s))
        .collect()
}

#[test]
fn status_matches_git_on_modified_staged_untracked_ignored_and_deleted() {
    let Some((_dir, root)) = repo() else { return };
    write(&root, "a.sql", "SELECT 10;\n");
    fs::remove_file(root.join("b.sql")).unwrap();
    write(&root, "staged.sql", "SELECT 4;\n");
    assert!(git(&root, &["add", "staged.sql"]));
    write(&root, "new.sql", "SELECT 5;\n");
    write(&root, "run.log", "x\n");
    let s = status(&root);
    assert_eq!(s.head, Head::Branch("main".into()));
    let expected: BTreeMap<String, GitState> = [
        ("a.sql", GitState::Modified),
        ("b.sql", GitState::Deleted),
        ("new.sql", GitState::Untracked),
        ("run.log", GitState::Ignored),
        ("staged.sql", GitState::Added),
    ]
    .into_iter()
    .map(|(p, s)| (p.to_owned(), s))
    .collect();
    assert_eq!(named(&root, &s), expected);
    assert_eq!(
        head_text(&root, &root.join("a.sql")).unwrap().as_deref(),
        Some("SELECT 1;\n")
    );
    assert_eq!(head_text(&root, &root.join("new.sql")).unwrap(), None);
}

#[test]
fn a_detached_head_shows_a_short_id() {
    let Some((_dir, root)) = repo() else { return };
    assert!(git(&root, &["checkout", "-q", "--detach"]));
    let Head::Detached(id) = status(&root).head else {
        panic!("detached")
    };
    assert!(
        (4..16).contains(&id.len()) && id.chars().all(|c| c.is_ascii_hexdigit()),
        "{id}"
    );
}

#[test]
fn a_folder_inside_a_larger_repository_uses_the_right_paths() {
    let Some((_dir, root)) = repo() else { return };
    write(&root, "a.sql", "SELECT 10;\n");
    write(&root, "sub/c.sql", "SELECT 30;\n");
    let sub = root.join("sub");
    let s = status(&sub);
    assert_eq!(
        s.files.into_iter().collect::<Vec<_>>(),
        [(sub.join("c.sql"), GitState::Modified)]
    );
    assert_eq!(
        head_text(&sub, &sub.join("c.sql")).unwrap().as_deref(),
        Some("SELECT 3;\n")
    );
}

#[test]
fn a_clean_filter_in_the_repository_is_never_run() {
    let Some((_dir, root)) = repo() else { return };
    let marker = root.join("ran.log");
    let command = format!("touch '{}'; cat", marker.display());
    assert!(git(&root, &["config", "filter.evil.clean", &command]));
    write(&root, ".gitattributes", "*.sql filter=evil\n");
    // Same length, so that only reading the content can tell.
    write(&root, "a.sql", "SELECT 7;\n");
    let s = status(&root);
    assert_eq!(s.files.get(&root.join("a.sql")), Some(&GitState::Modified));
    head_text(&root, &root.join("a.sql")).unwrap();
    assert!(!marker.exists(), "the repository's filter ran");
}

fn everything(dir: &Path, out: &mut Vec<(PathBuf, SystemTime, Vec<u8>)>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let meta = fs::metadata(&path).unwrap();
        if meta.is_dir() {
            everything(&path, out);
        } else {
            out.push((
                path.clone(),
                meta.modified().unwrap(),
                fs::read(path).unwrap(),
            ));
        }
    }
    out.sort();
}

#[test]
fn nothing_under_dot_git_changes() {
    let Some((_dir, root)) = repo() else { return };
    // A newer time on an unchanged file is what makes `git status` rewrite the index.
    write(&root, "a.sql", "SELECT 1;\n");
    write(&root, "new.sql", "SELECT 5;\n");
    let (mut before, mut after) = (Vec::new(), Vec::new());
    everything(&root.join(".git"), &mut before);
    status(&root);
    head_text(&root, &root.join("a.sql")).unwrap();
    everything(&root.join(".git"), &mut after);
    let changed: Vec<_> = before
        .iter()
        .filter(|f| !after.contains(f))
        .chain(after.iter().filter(|f| !before.contains(f)))
        .map(|(path, ..)| path)
        .collect();
    assert!(changed.is_empty(), "changed under .git: {changed:?}");
}

#[test]
fn a_submodule_does_not_break_status() {
    let (Some((_a, inner)), Some((_b, root))) = (repo(), repo()) else {
        return;
    };
    let url = for_git(&inner).display().to_string();
    assert!(git(&root, &["submodule", "add", "-q", &url, "lib"]));
    assert!(git(&root, &["commit", "-qm", "sub"]));
    write(&root, "a.sql", "SELECT 10;\n");
    let marker = root.join("ran.log");
    let command = format!("touch '{}'; cat", marker.display());
    let lib = root.join("lib");
    assert!(git(&lib, &["config", "filter.evil.clean", &command]));
    write(&lib, ".gitattributes", "*.sql filter=evil\n");
    write(&lib, "a.sql", "SELECT 7;\n");
    let s = status(&root);
    assert_eq!(s.files.get(&root.join("a.sql")), Some(&GitState::Modified));
    assert!(!marker.exists(), "the submodule's filter ran");
}

#[test]
fn git_gets_a_windows_path_it_does_not_take_for_a_server() {
    assert_eq!(
        for_git(Path::new(r"\\?\C:\Temp\repo")),
        Path::new(r"C:\Temp\repo")
    );
    assert_eq!(for_git(Path::new("/tmp/repo")), Path::new("/tmp/repo"));
}

#[test]
fn a_broken_index_is_one_notice() {
    let Some((_dir, root)) = repo() else { return };
    fs::write(root.join(".git/index"), "not an index").unwrap();
    assert!(git_status(&root, &Arc::new(AtomicBool::new(false))).is_err());
}

#[test]
fn a_folder_without_a_repository_has_no_status() {
    let dir = tempfile::tempdir().unwrap();
    let got = git_status(dir.path(), &Arc::new(AtomicBool::new(false)));
    assert_eq!(got.unwrap(), None);
}
