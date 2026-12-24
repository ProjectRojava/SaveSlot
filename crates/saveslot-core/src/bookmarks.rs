//! Bookmarks: lines of files and consoles, and database objects. Pure: keeping a line bookmark on
//! its line as the text changes, and the rules of the letters and digits.

use serde::{Deserialize, Serialize};
use similar::{Algorithm, DiffOp, capture_diff_slices};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectRefKey {
    pub database: String,
    pub schema: String,
    pub name: String,
    /// The object kind's label.
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BookmarkTarget {
    /// `key` is the local-history key of a file or console; `line` counts from 1.
    Line {
        key: String,
        line: u32,
    },
    Object(ObjectRefKey),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmark {
    pub target: BookmarkTarget,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mnemonic: Option<char>,
    /// What an object bookmark is called. Empty for a line: SQL can hold secrets, so the line is
    /// read from the file when it is shown.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmarks {
    #[serde(default, rename = "bookmark")]
    pub items: Vec<Bookmark>,
}

impl Bookmarks {
    fn position(&self, target: &BookmarkTarget) -> Option<usize> {
        self.items.iter().position(|b| b.target == *target)
    }

    /// Add a bookmark, or remove the one that is there. Returns whether it was added.
    pub fn toggle(&mut self, target: BookmarkTarget, text: &str) -> bool {
        match self.position(&target) {
            Some(i) => {
                self.items.remove(i);
                false
            }
            None => {
                self.items.push(Bookmark {
                    target,
                    mnemonic: None,
                    text: text.to_owned(),
                });
                true
            }
        }
    }

    /// Give `target` the digit or letter `c`, taking it from wherever it was. `false` for any
    /// other character.
    pub fn set_mnemonic(&mut self, target: BookmarkTarget, text: &str, c: char) -> bool {
        if !c.is_ascii_alphanumeric() {
            return false;
        }
        let c = c.to_ascii_uppercase();
        for b in &mut self.items {
            if b.mnemonic == Some(c) {
                b.mnemonic = None;
            }
        }
        if self.position(&target).is_none() {
            self.toggle(target.clone(), text);
        }
        if let Some(i) = self.position(&target) {
            self.items[i].mnemonic = Some(c);
        }
        true
    }

    /// The bookmarked lines of one file or console.
    pub fn lines_of(&self, key: &str) -> Vec<(u32, Option<char>)> {
        self.items
            .iter()
            .filter_map(|b| match &b.target {
                BookmarkTarget::Line { key: k, line } if k == key => Some((*line, b.mnemonic)),
                _ => None,
            })
            .collect()
    }

    /// The text of `key` changed from `old` to `new`: its bookmarks move with their lines, and
    /// those whose line is gone are dropped. Returns whether anything changed.
    pub fn follow(&mut self, key: &str, old: &str, new: &str) -> bool {
        let lines: Vec<u32> = self.lines_of(key).into_iter().map(|(l, _)| l).collect();
        if lines.is_empty() {
            return false;
        }
        let moved = move_lines(&lines, old, new);
        if moved.iter().zip(&lines).all(|(m, l)| *m == Some(*l)) {
            return false;
        }
        let mut moved = moved.into_iter();
        let mut taken = Vec::new();
        self.items.retain_mut(|b| match &mut b.target {
            BookmarkTarget::Line { key: k, line } if k == key => match moved.next().flatten() {
                // Two lines joined into one keep one bookmark.
                Some(to) if !taken.contains(&to) => {
                    taken.push(to);
                    *line = to;
                    true
                }
                _ => false,
            },
            _ => true,
        });
        true
    }

    /// A file or folder was renamed: `from` and `to` are history keys.
    pub fn rename(&mut self, from: &str, to: &str) -> bool {
        let mut any = false;
        for b in &mut self.items {
            if let BookmarkTarget::Line { key, .. } = &mut b.target
                && let Some(rest) = key.strip_prefix(from)
                && (rest.is_empty() || rest.starts_with('/'))
            {
                *key = format!("{to}{rest}");
                any = true;
            }
        }
        any
    }
}

/// Where each of `lines` (from 1) of `old` is in `new`; `None` for a line that was removed.
pub fn move_lines(lines: &[u32], old: &str, new: &str) -> Vec<Option<u32>> {
    let before: Vec<&str> = old.split('\n').collect();
    let after: Vec<&str> = new.split('\n').collect();
    let ops = capture_diff_slices(Algorithm::Patience, &before, &after);
    lines
        .iter()
        .map(|&line| {
            let at = (line as usize).checked_sub(1)?;
            let to = ops.iter().find_map(|op| match *op {
                DiffOp::Equal {
                    old_index,
                    new_index,
                    len,
                } => (old_index..old_index + len)
                    .contains(&at)
                    .then(|| new_index + (at - old_index)),
                // Edited lines keep their place in the block.
                DiffOp::Replace {
                    old_index,
                    old_len,
                    new_index,
                    new_len,
                } => ((old_index..old_index + old_len).contains(&at) && at - old_index < new_len)
                    .then(|| new_index + (at - old_index)),
                DiffOp::Delete { .. } | DiffOp::Insert { .. } => None,
            })?;
            u32::try_from(to + 1).ok()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "a\nb\nc\nd";

    fn line(n: u32) -> BookmarkTarget {
        BookmarkTarget::Line {
            key: "file:/p/a.sql".into(),
            line: n,
        }
    }

    #[test]
    fn a_bookmark_follows_lines_inserted_above() {
        assert_eq!(
            move_lines(&[1, 3], TEXT, "x\ny\na\nb\nc\nd"),
            [Some(3), Some(5)]
        );
        // Editing the line, or breaking it, keeps the bookmark on its first part.
        assert_eq!(move_lines(&[3], TEXT, "a\nb\nc!\nd"), [Some(3)]);
        assert_eq!(move_lines(&[3], TEXT, "a\nb\nc1\nc2\nd"), [Some(3)]);
    }

    #[test]
    fn a_deleted_line_drops_its_bookmark() {
        assert_eq!(move_lines(&[2, 3], TEXT, "a\nc\nd"), [None, Some(2)]);
        let mut marks = Bookmarks::default();
        assert!(marks.toggle(line(2), ""));
        assert!(marks.toggle(line(3), ""));
        assert!(marks.follow("file:/p/a.sql", TEXT, "a\nc\nd"));
        assert_eq!(marks.lines_of("file:/p/a.sql"), [(2, None)]);
        assert!(!marks.follow("file:/p/a.sql", "a\nc\nd", "a\nc\nd\ne"));
    }

    #[test]
    fn a_mnemonic_moves_to_the_new_place() {
        let mut marks = Bookmarks::default();
        assert!(marks.set_mnemonic(line(1), "", 'q'));
        assert!(marks.set_mnemonic(line(4), "", 'Q'));
        assert_eq!(marks.lines_of("file:/p/a.sql"), [(1, None), (4, Some('Q'))]);
        assert!(!marks.set_mnemonic(line(4), "", '!'));
        assert!(!marks.toggle(line(4), ""));
        assert_eq!(marks.lines_of("file:/p/a.sql"), [(1, None)]);
    }

    #[test]
    fn a_renamed_folder_takes_its_bookmarks_along() {
        let mut marks = Bookmarks::default();
        marks.toggle(line(1), "");
        assert!(!marks.rename("file:/p/a", "file:/p/z"));
        assert!(marks.rename("file:/p", "file:/q"));
        assert_eq!(marks.lines_of("file:/q/a.sql"), [(1, None)]);
    }
}
