//! Writes an import: all of it or nothing. What it replaces is copied first.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::{Merged, Setup};
use crate::Store;
use crate::fsutil::write_private;

/// Where the copies go, a folder for each import.
const COPIES: &str = "before-import";
const COPIES_KEPT: usize = 5;
/// How the folders are named, in universal time.
const STAMP: &str = "%Y-%m-%d %H.%M.%S";

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    /// Something here is not as it was in the preview; this is how it is now.
    #[error("the settings on this computer were changed meanwhile")]
    Changed(Box<Setup>),
    #[error("{} could not be written: {source}", path.display())]
    Write {
        path: PathBuf,
        source: io::Error,
        /// Whether everything is as it was before.
        put_back: bool,
    },
}

/// A file that was written, and what it held.
struct Written<'a> {
    path: PathBuf,
    before: Option<&'a str>,
}

impl Store {
    /// Writes `merged`, if everything is still as in `seen`. The folder with the copies of what
    /// was replaced, if anything was.
    pub fn import(&self, merged: &Merged, seen: &Setup) -> Result<Option<PathBuf>, ImportError> {
        let now = self.read_setup(seen.os, seen.catalogue);
        if !now.is_as(seen) {
            return Err(ImportError::Changed(Box::new(now)));
        }
        let copies = self.copy_first(merged, seen)?;
        let mut written: Vec<Written> = Vec::new();
        for (name, text) in &merged.files {
            let path = self.config_dir.join(name);
            let before = seen.text(name);
            let done = match before {
                // One that some systems write in another way, and so was not found.
                None if fs::symlink_metadata(&path).is_ok() => {
                    Err(io::Error::from(io::ErrorKind::AlreadyExists))
                }
                _ => write_private(&path, text.as_bytes()),
            };
            if let Err(source) = done {
                let put_back = put_back(&written);
                if put_back && let Some(copies) = &copies {
                    // They hold what is there again.
                    let _ = fs::remove_dir_all(copies);
                }
                return Err(ImportError::Write {
                    path,
                    source,
                    put_back,
                });
            }
            written.push(Written { path, before });
        }
        if let Some(copies) = &copies {
            self.remove_old_copies(copies);
        }
        Ok(copies)
    }

    fn copy_first(&self, merged: &Merged, seen: &Setup) -> Result<Option<PathBuf>, ImportError> {
        let replaced: Vec<(&String, &str)> = merged
            .files
            .keys()
            .filter_map(|name| Some((name, seen.text(name)?)))
            .collect();
        if replaced.is_empty() {
            return Ok(None);
        }
        let all = self.config_dir.join(COPIES);
        let now = chrono::DateTime::<chrono::Utc>::from(SystemTime::now()).format(STAMP);
        let name = now.to_string();
        // After the last of this second: a lower number may be free because it was removed as old.
        let last = copies_in(&all)
            .into_iter()
            .filter(|(age, _)| stamp_of(&name).is_some_and(|(time, _)| time == age.0))
            .map(|((_, n), _)| n)
            .max();
        let folder = all.join(match last {
            Some(n) => format!("{name} ({})", n.saturating_add(1)),
            None => name,
        });
        for (name, text) in replaced {
            let path = folder.join(name);
            write_private(&path, text.as_bytes()).map_err(|source| {
                // Nothing here was changed yet, and half a set of copies is of no use.
                let _ = fs::remove_dir_all(&folder);
                ImportError::Write {
                    path,
                    source,
                    put_back: true,
                }
            })?;
        }
        Ok(Some(folder))
    }

    /// Never the `newest`, whatever the clock said when the others were made.
    fn remove_old_copies(&self, newest: &Path) {
        let mut others = copies_in(&self.config_dir.join(COPIES));
        others.retain(|(_, path)| path != newest);
        others.sort();
        let old = others.len().saturating_sub(COPIES_KEPT - 1);
        for (_, path) in others.iter().take(old) {
            if let Err(e) = fs::remove_dir_all(path) {
                tracing::warn!("could not remove old copies: {e}");
            }
        }
    }
}

/// When copies were made, and which of that second they are.
type Age = (chrono::NaiveDateTime, u32);

/// The folders named as [`Store::import`] names them. Others are the user's.
fn copies_in(folder: &Path) -> Vec<(Age, PathBuf)> {
    fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| Some((stamp_of(e.file_name().to_str()?)?, e.path())))
        .collect()
}

fn stamp_of(name: &str) -> Option<Age> {
    let (stamp, n) = match name.split_once(" (") {
        Some((stamp, n)) => (stamp, n.strip_suffix(')')?.parse().ok()?),
        None => (name, 1),
    };
    let time = chrono::NaiveDateTime::parse_from_str(stamp, STAMP).ok()?;
    Some((time, n))
}

fn put_back(written: &[Written]) -> bool {
    let mut all = true;
    for file in written.iter().rev() {
        let done = match file.before {
            Some(text) => write_private(&file.path, text.as_bytes()),
            None => fs::remove_file(&file.path),
        };
        if let Err(e) = done {
            tracing::warn!("an import could not be undone: {e}");
            all = false;
        }
    }
    all
}
