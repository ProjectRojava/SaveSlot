//! The `.sql` files of a DDL folder, in the order they are to be applied. Schema compare and DDL
//! folder data sources read through here. It only reads, and follows no link below the folder.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use saveslot_core::workspace::RelPath;

/// More `.sql` than this is refused: the files are held in memory.
const MAX_DDL_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DdlText {
    /// Path inside the folder, with `/`.
    pub name: String,
    /// Without a byte-order mark.
    pub text: String,
}

/// A file, folder or `read_first` entry that could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadFile {
    pub name: String,
    /// Completes a sentence that starts with the name.
    pub why: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DdlFolder {
    pub files: Vec<DdlText>,
    pub unread: Vec<UnreadFile>,
}

#[derive(Debug, thiserror::Error)]
pub enum DdlFolderError {
    #[error("{} does not exist.", .0.display())]
    Missing(PathBuf),
    #[error("Cannot read {}: {}", .0.display(), .1)]
    Unreadable(PathBuf, io::Error),
    #[error("The .sql files of {} are larger than {} MB.", .0.display(), MAX_DDL_BYTES / 1024 / 1024)]
    TooLarge(PathBuf),
    #[error("Reading the folder was cancelled.")]
    Cancelled,
}

/// What the walk saw under a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seen {
    Folder,
    SqlFile,
    OtherFile,
    Link,
    /// Git's own folder.
    Git,
    /// A folder that could not be listed, and is reported itself.
    Unlisted,
}

#[derive(Default)]
struct Walk {
    /// Every `.sql` file as `(name, path)`, in name order.
    files: Vec<(String, PathBuf)>,
    seen: BTreeMap<String, Seen>,
    unread: Vec<UnreadFile>,
}

/// Every `.sql` file below `root`: those `read_first` names (files or folders inside `root`) in
/// its order, then the rest by name. What cannot be read is listed, and the others are read.
pub fn read_ddl_folder(
    root: &Path,
    read_first: &[String],
    cancel: &AtomicBool,
) -> Result<DdlFolder, DdlFolderError> {
    read_within(root, read_first, cancel, MAX_DDL_BYTES)
}

fn read_within(
    root: &Path,
    read_first: &[String],
    cancel: &AtomicBool,
    limit: u64,
) -> Result<DdlFolder, DdlFolderError> {
    let mut walk = walk(root, cancel)?;
    let order = order(&mut walk, read_first);
    let mut folder = DdlFolder {
        files: Vec::new(),
        unread: walk.unread,
    };
    let mut left = limit;
    for i in order {
        if cancel.load(Ordering::Relaxed) {
            return Err(DdlFolderError::Cancelled);
        }
        let (name, path) = &walk.files[i];
        // One byte more than is allowed tells a file that is too large from one that fits, also
        // when it grows while being read.
        let mut bytes = Vec::new();
        let read = fs::File::open(path)
            .and_then(|f| f.take(left.saturating_add(1)).read_to_end(&mut bytes));
        let size = bytes.len() as u64;
        if size > left {
            return Err(DdlFolderError::TooLarge(root.to_path_buf()));
        }
        left -= size;
        let why = match read {
            Err(e) => e.to_string(),
            Ok(_) => match String::from_utf8(bytes) {
                Ok(mut text) => {
                    if text.starts_with('\u{feff}') {
                        text.remove(0);
                    }
                    folder.files.push(DdlText {
                        name: name.clone(),
                        text,
                    });
                    continue;
                }
                Err(_) => "is not UTF-8 text".to_owned(),
            },
        };
        folder.unread.push(UnreadFile {
            name: name.clone(),
            why,
        });
    }
    Ok(folder)
}

fn walk(root: &Path, cancel: &AtomicBool) -> Result<Walk, DdlFolderError> {
    let mut walk = Walk::default();
    let mut folders = vec![(String::new(), root.to_path_buf())];
    while let Some((folder, dir)) = folders.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Err(DdlFolderError::Cancelled);
        }
        let listed = fs::read_dir(&dir).and_then(|entries| entries.collect::<io::Result<Vec<_>>>());
        let entries = match listed {
            Ok(entries) => entries,
            Err(e) if folder.is_empty() => {
                return Err(match e.kind() {
                    io::ErrorKind::NotFound => DdlFolderError::Missing(dir),
                    _ => DdlFolderError::Unreadable(dir, e),
                });
            }
            Err(e) => {
                walk.seen.insert(folder.clone(), Seen::Unlisted);
                walk.unread.push(UnreadFile {
                    name: folder,
                    why: e.to_string(),
                });
                continue;
            }
        };
        for entry in entries {
            let file_name = entry.file_name();
            let name = match folder.as_str() {
                "" => file_name.to_string_lossy().into_owned(),
                _ => format!("{folder}/{}", file_name.to_string_lossy()),
            };
            let path = entry.path();
            // The entry's own type: a link is neither a folder nor a file.
            let seen = match entry.file_type() {
                Err(e) => {
                    walk.unread.push(UnreadFile {
                        name,
                        why: e.to_string(),
                    });
                    continue;
                }
                Ok(kind) if kind.is_symlink() => Seen::Link,
                Ok(kind) if kind.is_dir() && file_name == ".git" => Seen::Git,
                Ok(kind) if kind.is_dir() => {
                    folders.push((name.clone(), path));
                    Seen::Folder
                }
                Ok(kind)
                    if kind.is_file()
                        && path
                            .extension()
                            .is_some_and(|x| x.eq_ignore_ascii_case("sql")) =>
                {
                    walk.files.push((name.clone(), path));
                    Seen::SqlFile
                }
                Ok(_) => Seen::OtherFile,
            };
            walk.seen.insert(name, seen);
        }
    }
    // A folder lists in no particular order.
    walk.files.sort();
    walk.unread.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(walk)
}

/// The indexes of `walk.files` in the order to read them. Entries of `read_first` that name
/// nothing to read are added to `walk.unread`.
fn order(walk: &mut Walk, read_first: &[String]) -> Vec<usize> {
    let mut taken = vec![false; walk.files.len()];
    let mut order = Vec::with_capacity(walk.files.len());
    for entry in read_first.iter().filter(|e| !e.trim().is_empty()) {
        // Checked here too: a hand-edited `connections.toml` is not validated on load.
        let Some(wanted) = RelPath::new(entry) else {
            walk.unread.push(UnreadFile {
                name: entry.clone(),
                why: "is outside the folder".to_owned(),
            });
            continue;
        };
        let wanted = wanted.as_str();
        let mut matched = false;
        for (i, (name, _)) in walk.files.iter().enumerate() {
            let below = name.strip_prefix(wanted);
            if wanted.is_empty() || below.is_some_and(|r| r.is_empty() || r.starts_with('/')) {
                matched = true;
                if !taken[i] {
                    taken[i] = true;
                    order.push(i);
                }
            }
        }
        if !matched && let Some(why) = why_nothing(&walk.seen, wanted) {
            walk.unread.push(UnreadFile {
                name: entry.clone(),
                why: why.to_owned(),
            });
        }
    }
    order.extend((0..taken.len()).filter(|&i| !taken[i]));
    order
}

/// Why `wanted` names no `.sql` file; `None` when that has been said already. Looked up among the
/// names the walk saw, so that it is the same on file systems that ignore case.
fn why_nothing(seen: &BTreeMap<String, Seen>, wanted: &str) -> Option<&'static str> {
    if wanted.is_empty() {
        return None;
    }
    // A link, say, on the way there is the reason whatever follows it.
    for (end, _) in wanted.match_indices('/') {
        match seen.get(&wanted[..end]) {
            Some(Seen::Folder) => {}
            Some(Seen::Link) => return Some("is a link, which is not followed"),
            Some(Seen::Git) => return Some("is left out"),
            Some(Seen::Unlisted) => return None,
            _ => return Some("does not exist"),
        }
    }
    match seen.get(wanted) {
        None => Some("does not exist"),
        Some(Seen::Link) => Some("is a link, which is not followed"),
        Some(Seen::Git) => Some("is left out"),
        Some(Seen::Unlisted) => None,
        Some(Seen::Folder) => Some("holds no .sql files"),
        Some(Seen::OtherFile | Seen::SqlFile) => Some("is not a .sql file"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(files: &[&str]) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        for f in files {
            write(d.path(), f, "SELECT 1;");
        }
        d
    }

    fn write(root: &Path, name: &str, text: impl AsRef<[u8]>) {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(root: &Path, read_first: &[&str]) -> DdlFolder {
        let first: Vec<String> = read_first.iter().map(|s| s.to_string()).collect();
        read_ddl_folder(root, &first, &AtomicBool::new(false)).unwrap()
    }

    fn names(folder: &DdlFolder) -> Vec<&str> {
        folder.files.iter().map(|f| f.name.as_str()).collect()
    }

    fn unread(folder: &DdlFolder) -> Vec<(&str, &str)> {
        folder
            .unread
            .iter()
            .map(|u| (u.name.as_str(), u.why.as_str()))
            .collect()
    }

    const BY_NAME: [&str; 5] = [
        "indexes/i.sql",
        "tables/a.sql",
        "tables/b.sql",
        "types.sql",
        "z.SQL",
    ];

    #[test]
    fn files_come_in_name_order_after_those_read_first() {
        let d = folder(&[
            "indexes/i.sql",
            "tables/b.sql",
            "tables/a.sql",
            "types.sql",
            "z.SQL",
            "notes.txt",
        ]);
        assert_eq!(names(&read(d.path(), &[])), BY_NAME);
        let ordered = [
            "types.sql",
            "tables/a.sql",
            "tables/b.sql",
            "indexes/i.sql",
            "z.SQL",
        ];
        for first in [["types.sql", "tables/"], ["types.sql", "tables\\"]] {
            let got = read(d.path(), &first);
            assert_eq!(names(&got), ordered, "{first:?}");
            assert_eq!(unread(&got), [], "{first:?}");
        }
        assert_eq!(
            names(&read(d.path(), &["tables/a.sql", "tables/"])),
            [
                "tables/a.sql",
                "tables/b.sql",
                "indexes/i.sql",
                "types.sql",
                "z.SQL"
            ]
        );
        for whole in [".", "", "  "] {
            let got = read(d.path(), &[whole]);
            assert_eq!(names(&got), BY_NAME, "{whole:?}");
            assert_eq!(unread(&got), [], "{whole:?}");
        }
    }

    #[test]
    fn an_entry_to_read_first_that_does_not_exist_is_reported() {
        let d = folder(&["tables/a.sql", "notes.txt"]);
        std::fs::create_dir(d.path().join("empty")).unwrap();
        // Names are compared as written, whatever the file system thinks of their case.
        let got = read(d.path(), &["types.sql", "Tables/", "notes.txt", "empty"]);
        assert_eq!(names(&got), ["tables/a.sql"]);
        assert_eq!(
            unread(&got),
            [
                ("types.sql", "does not exist"),
                ("Tables/", "does not exist"),
                ("notes.txt", "is not a .sql file"),
                ("empty", "holds no .sql files"),
            ]
        );
    }

    #[test]
    fn a_file_that_is_not_utf8_is_reported_and_the_rest_is_read() {
        let d = folder(&["a.sql", "c.sql"]);
        write(d.path(), "b.sql", [b'-', b'-', 0xff, 0xfe]);
        let got = read(d.path(), &[]);
        assert_eq!(names(&got), ["a.sql", "c.sql"]);
        assert_eq!(unread(&got), [("b.sql", "is not UTF-8 text")]);
    }

    #[test]
    fn a_byte_order_mark_is_not_part_of_the_text() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), "a.sql", "\u{feff}SELECT 1;\r\nSELECT 2;");
        assert_eq!(read(d.path(), &[]).files[0].text, "SELECT 1;\r\nSELECT 2;");
    }

    #[test]
    fn an_empty_folder_reads_as_nothing() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(read(d.path(), &[]), DdlFolder::default());
    }

    #[test]
    fn a_missing_folder_is_an_error() {
        let d = folder(&["a.sql"]);
        let never = AtomicBool::new(false);
        let missing = read_ddl_folder(&d.path().join("gone"), &[], &never);
        assert!(
            matches!(missing, Err(DdlFolderError::Missing(_))),
            "{missing:?}"
        );
        let file = read_ddl_folder(&d.path().join("a.sql"), &[], &never);
        assert!(
            matches!(file, Err(DdlFolderError::Unreadable(..))),
            "{file:?}"
        );
    }

    #[test]
    fn a_cancelled_read_stops() {
        let d = folder(&["a.sql"]);
        let got = read_ddl_folder(d.path(), &[], &AtomicBool::new(true));
        assert!(matches!(got, Err(DdlFolderError::Cancelled)), "{got:?}");
    }

    #[cfg(unix)]
    #[test]
    fn links_are_not_followed() {
        use std::os::unix::fs::symlink;
        let outside = folder(&["secret.sql"]);
        let d = folder(&["a.sql"]);
        symlink(outside.path(), d.path().join("linked")).unwrap();
        symlink(outside.path().join("secret.sql"), d.path().join("s.sql")).unwrap();
        let got = read(d.path(), &["s.sql", "linked/", "linked/secret.sql"]);
        assert_eq!(names(&got), ["a.sql"]);
        let why = "is a link, which is not followed";
        assert_eq!(
            unread(&got),
            [("s.sql", why), ("linked/", why), ("linked/secret.sql", why)]
        );
        // The folder itself may be one: the caller decides about that.
        let link = outside.path().join("to_folder");
        symlink(d.path(), &link).unwrap();
        assert_eq!(names(&read(&link, &[])), ["a.sql"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_opened_is_reported_and_the_rest_is_read() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = folder(&["a.sql", "locked/b.sql"]);
        let locked = d.path().join("locked");
        let mode = |m| std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(m));
        mode(0o000).unwrap();
        let got = read(d.path(), &["locked/b.sql"]);
        mode(0o755).unwrap();
        assert_eq!(names(&got), ["a.sql"]);
        // Once: the entry below it is not said to be missing.
        assert_eq!(got.unread.len(), 1, "{:?}", got.unread);
        assert_eq!(got.unread[0].name, "locked");
    }

    #[test]
    fn the_git_folder_is_left_out() {
        let d = folder(&[".git/x.sql", "sub/.git/y.sql", ".ci/z.sql"]);
        let got = read(d.path(), &[".git/x.sql"]);
        assert_eq!(names(&got), [".ci/z.sql"]);
        assert_eq!(unread(&got), [(".git/x.sql", "is left out")]);
    }

    #[test]
    fn an_entry_to_read_first_that_leads_out_is_not_read() {
        let outside = folder(&["secret.sql", "d/a.sql"]);
        let root = outside.path().join("d");
        let absolute = outside.path().join("secret.sql");
        let absolute = absolute.to_str().unwrap();
        let got = read(&root, &["../secret.sql", "..\\secret.sql", absolute]);
        assert_eq!(names(&got), ["a.sql"]);
        let why = "is outside the folder";
        assert_eq!(
            unread(&got),
            [
                ("../secret.sql", why),
                ("..\\secret.sql", why),
                (absolute, why)
            ]
        );
    }

    #[test]
    fn more_than_the_limit_is_refused() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), "a.sql", "123456");
        write(d.path(), "b.sql", "7890");
        let never = AtomicBool::new(false);
        let at_limit = read_within(d.path(), &[], &never, 10).unwrap();
        assert_eq!(at_limit.files.len(), 2);
        write(d.path(), "b.sql", "78901");
        let over = read_within(d.path(), &[], &never, 10);
        assert!(matches!(over, Err(DdlFolderError::TooLarge(_))), "{over:?}");
    }
}
