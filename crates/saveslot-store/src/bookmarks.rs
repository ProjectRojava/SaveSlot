//! Where bookmarks are kept: `.saveslot/local/bookmarks.toml` in a workspace (this user's own,
//! ignored by Git), else `bookmarks.toml` in the config folder.

use std::io;
use std::path::{Path, PathBuf};

use saveslot_core::bookmarks::{BookmarkTarget, Bookmarks};

use crate::fsutil::atomic_write;
use crate::workspace::{read_small, workspace_local_file};

/// A file inside the workspace, so that the folder can be moved.
const INSIDE: &str = "file:./";

fn read(path: &Path) -> Bookmarks {
    read_small(path)
        .ok()
        .and_then(|text| toml::from_str(&text).ok())
        .unwrap_or_default()
}

fn rekey(marks: &mut Bookmarks, from: &str, to: &str) {
    for b in &mut marks.items {
        if let BookmarkTarget::Line { key, .. } = &mut b.target
            && let Some(rest) = key.strip_prefix(from)
        {
            *key = format!("{to}{rest}");
        }
    }
}

fn inside(root: &Path) -> String {
    format!("file:{}{}", root.display(), std::path::MAIN_SEPARATOR)
}

/// The bookmarks of the workspace `root`, or without one those in `config_dir`.
pub fn load_bookmarks(root: Option<&Path>, config_dir: &Path) -> Bookmarks {
    match root {
        None => read(&config_dir.join("bookmarks.toml")),
        Some(root) => {
            let mut marks = workspace_local_file(root, "local/bookmarks.toml")
                .map_or_else(Bookmarks::default, |path| read(&path));
            rekey(&mut marks, INSIDE, &inside(root));
            marks
        }
    }
}

pub fn save_bookmarks(root: Option<&Path>, config_dir: &Path, marks: &Bookmarks) -> io::Result<()> {
    let mut marks = marks.clone();
    let path: PathBuf = match root {
        None => config_dir.join("bookmarks.toml"),
        Some(root) => {
            rekey(&mut marks, &inside(root), INSIDE);
            workspace_local_file(root, "local/bookmarks.toml")
                .ok_or_else(|| io::Error::other(".saveslot/ is not a folder of this workspace"))?
        }
    };
    let text = toml::to_string_pretty(&marks).map_err(io::Error::other)?;
    atomic_write(&path, text.as_bytes(), false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_workspace_keeps_its_own_and_can_be_moved() {
        let dir = tempfile::tempdir().unwrap();
        let config = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap().join("a");
        fs::create_dir(&root).unwrap();
        let mut marks = Bookmarks::default();
        marks.toggle(
            BookmarkTarget::Line {
                key: format!("file:{}", root.join("q.sql").display()),
                line: 3,
            },
            "",
        );
        save_bookmarks(Some(&root), config.path(), &marks).unwrap();
        assert_eq!(load_bookmarks(Some(&root), config.path()), marks);
        assert_eq!(load_bookmarks(None, config.path()), Bookmarks::default());
        assert_eq!(
            fs::read_to_string(root.join(".saveslot/.gitignore")).unwrap(),
            "local/\n"
        );
        let moved = root.with_file_name("b");
        fs::rename(&root, &moved).unwrap();
        let loaded = load_bookmarks(Some(&moved), config.path());
        assert_eq!(
            loaded.lines_of(&format!("file:{}", moved.join("q.sql").display())),
            [(3, None)]
        );
    }
}
