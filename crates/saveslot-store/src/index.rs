//! The index of a workspace's files: every file's path, and what a parser found in the SQL ones.
//! Hidden files and folders and links are left out. The parser comes in as a function, so the
//! store does not depend on the SQL analysis.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use saveslot_core::workspace::RelPath;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::files::read_text;
use crate::fsutil::atomic_write;

/// The same bounds as the Files window.
const MAX_FILES: usize = 20_000;
const MAX_DEPTH: usize = 32;
const MAX_CACHE: u64 = 64 * 1024 * 1024;

type Parse<'a, S> = &'a dyn Fn(&RelPath, &str) -> Vec<S>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IndexEntry<S> {
    /// Size and time of the file when it was read.
    pub stamp: (u64, Option<SystemTime>),
    pub symbols: Vec<S>,
}

#[derive(Serialize, Deserialize)]
struct Cache<E> {
    /// A new release may parse differently: its predecessor's cache is not used.
    release: String,
    files: Vec<(String, E)>,
}

#[derive(Debug, Clone)]
pub struct FileIndex<S> {
    files: BTreeMap<RelPath, IndexEntry<S>>,
}

struct Walk<'a, S> {
    parse: Parse<'a, S>,
    /// Entries that can be taken over if the file has not changed.
    known: HashMap<RelPath, IndexEntry<S>>,
    cancel: &'a AtomicBool,
}

impl<S> Default for FileIndex<S> {
    fn default() -> Self {
        Self {
            files: BTreeMap::new(),
        }
    }
}

impl<S> FileIndex<S> {
    pub fn rebuild(root: &Path, parse: Parse<'_, S>, cancel: &AtomicBool) -> Self {
        let mut index = Self::default();
        let mut walk = Walk {
            parse,
            known: HashMap::new(),
            cancel,
        };
        index.walk(root, &RelPath::root(), 0, &mut walk);
        index
    }

    /// Bring the entries for `changed` (absolute paths under `root`) up to date. A folder is read
    /// again as a whole; a path that is gone takes everything under it along.
    pub fn update(&mut self, root: &Path, changed: &[PathBuf], parse: Parse<'_, S>) {
        let never = AtomicBool::new(false);
        for path in changed {
            let Some(rel) = path
                .strip_prefix(root)
                .ok()
                .and_then(Path::to_str)
                .and_then(RelPath::new)
            else {
                continue;
            };
            let hidden = rel.as_str().split('/').any(|c| c.starts_with('.'));
            let through_a_link = path
                .ancestors()
                .take_while(|a| *a != root)
                .any(|a| fs::symlink_metadata(a).is_ok_and(|m| m.is_symlink()));
            if hidden || through_a_link {
                continue;
            }
            self.forget(&rel);
            let mut walk = Walk {
                parse,
                known: HashMap::new(),
                cancel: &never,
            };
            let depth = rel.as_str().matches('/').count();
            match fs::symlink_metadata(path) {
                Ok(m) if m.is_dir() => self.walk(path, &rel, depth + 1, &mut walk),
                Ok(m) if m.is_file() => self.add(path, rel, &m, &mut walk),
                _ => {}
            }
        }
    }

    pub fn files(&self) -> impl Iterator<Item = (&RelPath, &IndexEntry<S>)> {
        self.files.iter()
    }

    fn forget(&mut self, rel: &RelPath) {
        if rel.as_str().is_empty() {
            self.files.clear();
            return;
        }
        self.files.retain(|p, _| {
            p.as_str()
                .strip_prefix(rel.as_str())
                .is_none_or(|rest| !rest.is_empty() && !rest.starts_with('/'))
        });
    }

    fn walk(&mut self, dir: &Path, rel: &RelPath, depth: usize, walk: &mut Walk<'_, S>) {
        if depth > MAX_DEPTH {
            return;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            if walk.cancel.load(Ordering::Relaxed) || self.files.len() >= MAX_FILES {
                return;
            }
            let name = entry.file_name();
            let Some(name) = name.to_str().filter(|n| !n.starts_with('.')) else {
                continue;
            };
            let child = match rel.as_str() {
                "" => RelPath::new(name),
                parent => RelPath::new(&format!("{parent}/{name}")),
            };
            // `metadata` of a directory entry does not follow links: they are left out.
            let (Some(child), Ok(meta)) = (child, entry.metadata()) else {
                continue;
            };
            if meta.is_dir() {
                self.walk(&entry.path(), &child, depth + 1, walk);
            } else if meta.is_file() {
                self.add(&entry.path(), child, &meta, walk);
            }
        }
    }

    fn add(&mut self, path: &Path, rel: RelPath, meta: &fs::Metadata, walk: &mut Walk<'_, S>) {
        if self.files.len() >= MAX_FILES {
            return;
        }
        let stamp = (meta.len(), meta.modified().ok());
        let entry = match walk.known.remove(&rel) {
            Some(known) if known.stamp == stamp => known,
            _ => {
                let sql = path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("sql"));
                let symbols = sql
                    .then(|| read_text(path).ok())
                    .flatten()
                    .map_or_else(Vec::new, |file| (walk.parse)(&rel, &file.text));
                IndexEntry { stamp, symbols }
            }
        };
        self.files.insert(rel, entry);
    }
}

impl<S: Serialize + DeserializeOwned> FileIndex<S> {
    /// The index of `root`, taking from `cache` the files that have not changed since.
    pub fn load(cache: &Path, root: &Path, parse: Parse<'_, S>, cancel: &AtomicBool) -> Self {
        let known = fs::metadata(cache)
            .ok()
            .filter(|m| m.is_file() && m.len() <= MAX_CACHE)
            .and_then(|_| fs::read(cache).ok())
            .and_then(|b| serde_json::from_slice::<Cache<IndexEntry<S>>>(&b).ok())
            .filter(|c| c.release == env!("CARGO_PKG_VERSION"))
            .map(|c| {
                c.files
                    .into_iter()
                    .filter_map(|(p, e)| Some((RelPath::new(&p)?, e)))
                    .collect()
            })
            .unwrap_or_default();
        let mut index = Self::default();
        let mut walk = Walk {
            parse,
            known,
            cancel,
        };
        index.walk(root, &RelPath::root(), 0, &mut walk);
        index
    }

    pub fn save(&self, cache: &Path) -> io::Result<()> {
        let out = Cache {
            release: env!("CARGO_PKG_VERSION").to_owned(),
            files: self
                .files
                .iter()
                .map(|(p, e)| (p.as_str().to_owned(), e))
                .collect(),
        };
        atomic_write(cache, &serde_json::to_vec(&out)?, false)
    }
}
