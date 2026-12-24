use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use saveslot_core::workspace::RelPath;

use crate::index::FileIndex;
use crate::watch::Watcher;

fn words(_: &RelPath, text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

fn rebuild(root: &Path) -> FileIndex<String> {
    FileIndex::rebuild(root, &words, &AtomicBool::new(false))
}

fn listed(index: &FileIndex<String>) -> Vec<(String, Vec<String>)> {
    index
        .files()
        .map(|(p, e)| (p.as_str().to_owned(), e.symbols.clone()))
        .collect()
}

fn project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    (dir, root)
}

fn put(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[test]
fn saveslot_local_is_not_indexed() {
    let (_dir, root) = project();
    let (_other, outside) = project();
    put(&outside, "far.sql", "far");
    put(&root, "a.sql", "one two");
    put(&root, "notes.txt", "not parsed");
    put(&root, ".saveslot/local/index.sql", "hidden");
    put(&root, ".git/x.sql", "hidden");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
    let mut index = rebuild(&root);
    let expected = vec![
        ("a.sql".to_owned(), vec!["one".to_owned(), "two".to_owned()]),
        ("notes.txt".to_owned(), vec![]),
    ];
    assert_eq!(listed(&index), expected);
    index.update(
        &root,
        &[
            root.join(".git/x.sql"),
            root.join(".saveslot/local/index.sql"),
            root.join("link"),
            root.join("link/far.sql"),
            outside.join("far.sql"),
        ],
        &words,
    );
    assert_eq!(listed(&index), expected);
}

#[test]
fn random_churn_leaves_the_index_equal_to_a_rebuild() {
    let (_dir, root) = project();
    let mut seed = 0x5eed_u64;
    let mut random = move |n: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 33) as usize % n
    };
    let mut index = rebuild(&root);
    let dirs = ["", "a", "a/b", "c"];
    for round in 0..300 {
        let mut changed = Vec::new();
        for step in 0..3 {
            let files: Vec<String> = rebuild(&root)
                .files()
                .map(|(p, _)| p.as_str().to_owned())
                .collect();
            let fresh = |random: &mut dyn FnMut(usize) -> usize| {
                let dir = dirs[random(dirs.len())];
                root.join(dir).join(format!("f{round}_{step}.sql"))
            };
            match random(8) {
                0 | 1 => {
                    let path = fresh(&mut random);
                    fs::create_dir_all(path.parent().unwrap()).unwrap();
                    fs::write(&path, format!("new {round}")).unwrap();
                    changed.push(path);
                }
                2 if !files.is_empty() => {
                    let path = root.join(&files[random(files.len())]);
                    fs::write(&path, format!("edited {round} {step}")).unwrap();
                    changed.push(path);
                }
                3 if !files.is_empty() => {
                    let from = root.join(&files[random(files.len())]);
                    let to = fresh(&mut random);
                    fs::create_dir_all(to.parent().unwrap()).unwrap();
                    fs::rename(&from, &to).unwrap();
                    changed.extend([from, to]);
                }
                4 if !files.is_empty() => {
                    let path = root.join(&files[random(files.len())]);
                    fs::remove_file(&path).unwrap();
                    changed.push(path);
                }
                5 => {
                    let path = root.join(dirs[1 + random(dirs.len() - 1)]);
                    if fs::remove_dir_all(&path).is_ok() {
                        changed.push(path);
                    }
                }
                6 => {
                    let from = root.join(dirs[1 + random(dirs.len() - 1)]);
                    let to = root.join(format!("d{round}_{step}"));
                    if fs::rename(&from, &to).is_ok() {
                        changed.extend([from, to]);
                    }
                }
                _ => {
                    // A folder that arrives with its files: only the folder is reported.
                    let to = root.join(format!("e{round}_{step}"));
                    put(&to, "in/it.sql", "moved in");
                    changed.push(to);
                }
            }
        }
        index.update(&root, &changed, &words);
        assert_eq!(listed(&index), listed(&rebuild(&root)), "round {round}");
    }
}

#[test]
fn a_stale_cache_is_reread() {
    let (_dir, root) = project();
    let (_cache_dir, cache_root) = project();
    let cache = cache_root.join("index.json");
    put(&root, "same.sql", "same");
    put(&root, "changed.sql", "before");
    put(&root, "gone.sql", "gone");
    rebuild(&root).save(&cache).unwrap();
    put(&root, "changed.sql", "after it");
    put(&root, "added.sql", "added");
    fs::remove_file(root.join("gone.sql")).unwrap();
    let read = std::cell::RefCell::new(BTreeSet::new());
    let parse = |p: &RelPath, t: &str| {
        read.borrow_mut().insert(p.as_str().to_owned());
        words(p, t)
    };
    let loaded = FileIndex::load(&cache, &root, &parse, &AtomicBool::new(false));
    assert_eq!(listed(&loaded), listed(&rebuild(&root)));
    assert_eq!(
        read.into_inner(),
        BTreeSet::from(["added.sql".to_owned(), "changed.sql".to_owned()])
    );
    fs::write(&cache, "not json").unwrap();
    let loaded = FileIndex::load(&cache, &root, &words, &AtomicBool::new(false));
    assert_eq!(listed(&loaded), listed(&rebuild(&root)));
}

fn reports(watcher: &Watcher, wanted: &Path) -> bool {
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until {
        if watcher.drain().iter().any(|p| p == wanted) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

/// macOS can report one write twice, more than 100 ms apart when the disk is busy.
fn wait_until_quiet(watcher: &Watcher) {
    let started = Instant::now();
    let mut last_report = started;
    while last_report.elapsed() < Duration::from_millis(500) {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the watcher keeps reporting changes"
        );
        std::thread::sleep(Duration::from_millis(20));
        if !watcher.drain().is_empty() {
            last_report = Instant::now();
        }
    }
}

#[test]
fn the_watcher_reports_a_new_file() {
    let (_dir, root) = project();
    fs::create_dir(root.join("sub")).unwrap();
    let watcher = Watcher::start(std::slice::from_ref(&root));
    assert_eq!(watcher.fallback(), None);
    put(&root, "sub/new.sql", "x");
    assert!(reports(&watcher, &root.join("sub/new.sql")));
    // Reading is not a change: an index that reads what changed must not go round for ever.
    wait_until_quiet(&watcher);
    fs::read_to_string(root.join("sub/new.sql")).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(watcher.drain(), Vec::<PathBuf>::new());
}

#[test]
fn polling_reports_changes_too() {
    let (_dir, root) = project();
    let watcher = Watcher::polling(
        std::slice::from_ref(&root),
        Duration::from_millis(50),
        "no watches left".to_owned(),
    );
    assert_eq!(watcher.fallback(), Some("no watches left"));
    put(&root, "new.sql", "x");
    assert!(reports(&watcher, &root.join("new.sql")));
}
