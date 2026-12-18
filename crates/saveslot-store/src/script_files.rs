//! Reading and rewriting a folder of `.sql` scripts for a rename (Phase 15h, ADR-074).
//!
//! A rename edits many files at once and must leave every one as it was if any write fails:
//! every file is checked against what the search saw, every new version is written to a
//! temporary file first, and only then are they moved into place; if a move fails, the files
//! already moved are put back.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// A script as the search read it.
#[derive(Debug, Clone)]
pub struct ScriptFile {
    pub path: PathBuf,
    pub text: String,
    pub len: u64,
    pub modified: Option<SystemTime>,
}

#[derive(Debug, thiserror::Error)]
pub enum ScriptFileError {
    #[error("{} changed since it was searched; search again.", .0.display())]
    Changed(PathBuf),
    #[error("could not write {}: {source}", path.display())]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
}

const MAX_FILES: usize = 20_000;
const MAX_DEPTH: usize = 32;
const MAX_BYTES: u64 = 8 * 1024 * 1024;

/// The `.sql` files under `root` (not hidden folders, not symlinks), up to a bound, with their
/// text. Files that are not UTF-8 or are very large are skipped.
pub fn read_folder(root: &Path, cancel: &std::sync::atomic::AtomicBool) -> Vec<ScriptFile> {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) || out.len() >= MAX_FILES {
            break;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name();
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            let Ok(kind) = e.file_type() else { continue };
            let path = e.path();
            if kind.is_dir() && depth < MAX_DEPTH {
                stack.push((path, depth + 1));
            } else if kind.is_file()
                && path
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("sql"))
            {
                let Ok(meta) = e.metadata() else { continue };
                if meta.len() > MAX_BYTES {
                    continue;
                }
                if let Ok(text) = fs::read_to_string(&path) {
                    out.push(ScriptFile {
                        len: meta.len(),
                        modified: meta.modified().ok(),
                        path,
                        text,
                    });
                }
            }
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// Writes `new_text` to every file, or to none. Each file must still be as `ScriptFile` says.
pub fn write_all_or_none(files: &[(ScriptFile, String)]) -> Result<(), ScriptFileError> {
    for (f, _) in files {
        let meta = fs::metadata(&f.path).map_err(|_| ScriptFileError::Changed(f.path.clone()))?;
        if meta.len() != f.len || meta.modified().ok() != f.modified {
            return Err(ScriptFileError::Changed(f.path.clone()));
        }
    }
    // Stage: every temp file is written before any file is touched.
    let mut staged: Vec<(PathBuf, PathBuf)> = Vec::new();
    let cleanup = |staged: &[(PathBuf, PathBuf)]| {
        for (tmp, _) in staged {
            let _ = fs::remove_file(tmp);
        }
    };
    for (f, new_text) in files {
        let mut tmp = f.path.as_os_str().to_owned();
        tmp.push(".saveslot-rename");
        let tmp = PathBuf::from(tmp);
        let written = fs::File::create(&tmp).and_then(|mut h| {
            h.write_all(new_text.as_bytes())?;
            h.sync_all()?;
            // Keep the file's permissions.
            fs::set_permissions(&tmp, fs::metadata(&f.path)?.permissions())
        });
        match written {
            Ok(()) => staged.push((tmp, f.path.clone())),
            Err(source) => {
                let _ = fs::remove_file(&tmp);
                cleanup(&staged);
                return Err(ScriptFileError::Write {
                    path: f.path.clone(),
                    source,
                });
            }
        }
    }
    // Move into place; on a failure put back what was moved.
    let mut moved: Vec<usize> = Vec::new();
    for (i, (tmp, path)) in staged.iter().enumerate() {
        if let Err(source) = fs::rename(tmp, path) {
            for &j in &moved {
                let _ = fs::write(&files[j].0.path, &files[j].0.text);
            }
            cleanup(&staged[i..]);
            return Err(ScriptFileError::Write {
                path: path.clone(),
                source,
            });
        }
        moved.push(i);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "saveslot-script-files-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_folder_is_read_without_hidden_folders_and_other_extensions() {
        let d = dir("read");
        fs::create_dir_all(d.join("a/b")).unwrap();
        fs::create_dir_all(d.join(".git")).unwrap();
        fs::write(d.join("a/b/x.sql"), "select 1").unwrap();
        fs::write(d.join("y.SQL"), "select 2").unwrap();
        fs::write(d.join("z.txt"), "no").unwrap();
        fs::write(d.join(".git/h.sql"), "no").unwrap();
        fs::write(d.join("bad.sql"), [0xff, 0xfe]).unwrap();
        let files = read_folder(&d, &AtomicBool::new(false));
        let names: Vec<_> = files
            .iter()
            .map(|f| f.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["x.sql", "y.SQL"]);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn every_file_is_rewritten_when_all_can_be() {
        let d = dir("ok");
        for i in 0..3 {
            fs::write(d.join(format!("{i}.sql")), format!("select {i}")).unwrap();
        }
        let files = read_folder(&d, &AtomicBool::new(false));
        let changes: Vec<_> = files
            .iter()
            .cloned()
            .map(|f| {
                let t = format!("{}!", f.text);
                (f, t)
            })
            .collect();
        write_all_or_none(&changes).unwrap();
        for i in 0..3 {
            assert_eq!(
                fs::read_to_string(d.join(format!("{i}.sql"))).unwrap(),
                format!("select {i}!")
            );
        }
        assert!(fs::read_dir(&d).unwrap().flatten().all(|e| {
            !e.file_name()
                .to_string_lossy()
                .ends_with(".saveslot-rename")
        }));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_file_that_changed_since_the_search_stops_everything() {
        let d = dir("changed");
        fs::write(d.join("a.sql"), "select 1").unwrap();
        fs::write(d.join("b.sql"), "select 2").unwrap();
        let files = read_folder(&d, &AtomicBool::new(false));
        fs::write(d.join("b.sql"), "select 2 -- edited meanwhile").unwrap();
        let changes: Vec<_> = files.into_iter().map(|f| (f, "x".to_owned())).collect();
        assert!(matches!(
            write_all_or_none(&changes),
            Err(ScriptFileError::Changed(_))
        ));
        assert_eq!(fs::read_to_string(d.join("a.sql")).unwrap(), "select 1");
        fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_write_that_fails_midway_leaves_every_file_as_it_was() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = dir("fail");
        fs::create_dir_all(d.join("locked")).unwrap();
        fs::write(d.join("a.sql"), "select 1").unwrap();
        fs::write(d.join("locked/b.sql"), "select 2").unwrap();
        let files = read_folder(&d, &AtomicBool::new(false));
        // The second directory cannot take a new file, as a read-only checkout cannot.
        fs::set_permissions(d.join("locked"), fs::Permissions::from_mode(0o555)).unwrap();
        let denied = fs::File::create(d.join("locked/probe")).is_err();
        let changes: Vec<_> = files
            .into_iter()
            .map(|f| (f, "changed".to_owned()))
            .collect();
        let result = write_all_or_none(&changes);
        fs::set_permissions(d.join("locked"), fs::Permissions::from_mode(0o755)).unwrap();
        if denied {
            assert!(matches!(result, Err(ScriptFileError::Write { .. })));
            assert_eq!(fs::read_to_string(d.join("a.sql")).unwrap(), "select 1");
            assert_eq!(
                fs::read_to_string(d.join("locked/b.sql")).unwrap(),
                "select 2"
            );
        } else {
            eprintln!("SKIP: running as a user that ignores directory permissions");
        }
        fs::remove_dir_all(&d).unwrap();
    }
}
