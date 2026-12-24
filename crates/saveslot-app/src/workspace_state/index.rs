//! The open workspace's file index: built off the UI thread when the folder is opened, then kept
//! up to date from what the watcher reports.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::{AppContext as _, Context, Task};
use saveslot_core::script::sql_dialect;
use saveslot_core::workspace::{RelPath, resolve_mapping};
use saveslot_lang::{SqlDialect, Symbol, symbols};
use saveslot_store::{FileIndex, Watcher, index_cache};

use super::WorkspaceState;

pub(crate) type Index = FileIndex<Symbol>;

/// How often reported changes are taken in.
const EVERY: Duration = Duration::from_millis(500);
/// The cache is only there to make the next start fast: no need to write it often.
const SAVE_EVERY: Duration = Duration::from_secs(30);

pub(super) struct Indexing {
    index: Option<Arc<Index>>,
    /// Stops a first read that is still going when the workspace closes.
    cancel: Arc<AtomicBool>,
    _task: Task<()>,
}

impl Drop for Indexing {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// The dialect a file is read in: its mapped data source's, else PostgreSQL's.
fn dialect_of(dialects: &HashMap<RelPath, SqlDialect>, path: &RelPath) -> SqlDialect {
    let mut at = Some(path.clone());
    while let Some(path) = at {
        if let Some(dialect) = dialects.get(&path) {
            return *dialect;
        }
        at = path.parent();
    }
    dialects.get(&RelPath::root()).copied().unwrap_or_default()
}

impl WorkspaceState {
    /// The dialect of every mapped file and folder.
    fn dialects(&self) -> HashMap<RelPath, SqlDialect> {
        self.mappings
            .keys()
            .filter_map(|path| {
                let source = resolve_mapping(&self.mappings, path).source?;
                let engine = self.source_in_file(source)?.engine;
                Some((path.clone(), sql_dialect(engine)))
            })
            .collect()
    }

    /// The files of the workspace, once they have been read.
    pub(crate) fn index(&self) -> Option<&Arc<Index>> {
        self.indexing.as_ref()?.index.as_ref()
    }

    pub(crate) fn start_index(&mut self, cx: &mut Context<Self>) {
        self.refresh_git(cx);
        let root = self.open.root.clone();
        let dialects = self.dialects();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let task = cx.spawn(async move |this, cx| {
            let at = root.clone();
            let (watcher, index) = cx
                .background_spawn(async move {
                    // Watch first, so nothing changes unnoticed while the files are read.
                    let watcher = Watcher::start(std::slice::from_ref(&at));
                    let parse =
                        |path: &RelPath, text: &str| symbols(text, dialect_of(&dialects, path));
                    let cache = index_cache(&at);
                    let index = match &cache {
                        Some(cache) => Index::load(cache, &at, &parse, &stop),
                        None => Index::rebuild(&at, &parse, &stop),
                    };
                    save(&index, cache, &stop);
                    (watcher, index)
                })
                .await;
            let mut index = Arc::new(index);
            let why = watcher.fallback().map(str::to_owned);
            let ready = this.update(cx, |w, cx| {
                w.watch_fallback = why;
                w.set_index(index.clone(), cx);
            });
            if ready.is_err() {
                return;
            }
            let (mut unsaved, mut saved) = (false, Instant::now());
            loop {
                cx.background_executor().timer(EVERY).await;
                let mut changed: Vec<PathBuf> = watcher.drain();
                changed.retain(|path| !own_write(&root, path));
                if changed.is_empty() && !unsaved {
                    continue;
                }
                // Git sees hidden files too, and a commit changes only `.git`.
                if !changed.is_empty() && this.update(cx, |w, cx| w.refresh_git(cx)).is_err() {
                    return;
                }
                let Ok(dialects) = this.update(cx, |w, _| w.dialects()) else {
                    return;
                };
                let write = saved.elapsed() >= SAVE_EVERY;
                let (at, mut next, any) = (root.clone(), index.clone(), !changed.is_empty());
                let next = cx
                    .background_spawn(async move {
                        if any {
                            let parse = |path: &RelPath, text: &str| {
                                symbols(text, dialect_of(&dialects, path))
                            };
                            Arc::make_mut(&mut next).update(&at, &changed, &parse);
                        }
                        if write {
                            save(&next, index_cache(&at), &AtomicBool::new(false));
                        }
                        next
                    })
                    .await;
                index = next;
                unsaved = !write && (unsaved || any);
                if write {
                    saved = Instant::now();
                }
                if any
                    && this
                        .update(cx, |w, cx| w.set_index(index.clone(), cx))
                        .is_err()
                {
                    return;
                }
            }
        });
        self.indexing = Some(Indexing {
            index: None,
            cancel,
            _task: task,
        });
    }

    fn set_index(&mut self, index: Arc<Index>, cx: &mut Context<Self>) {
        if let Some(indexing) = &mut self.indexing {
            indexing.index = Some(index);
            cx.notify();
        }
    }
}

/// Whether `path` is one of SaveSlot's own files, which would otherwise be seen as a change, be
/// taken in and saved again, for ever.
fn own_write(root: &std::path::Path, path: &std::path::Path) -> bool {
    path.starts_with(root.join(".saveslot/local"))
}

/// A half-read index is not cached.
fn save(index: &Index, cache: Option<PathBuf>, stopped: &AtomicBool) {
    if let Some(cache) = cache
        && !stopped.load(Ordering::Relaxed)
        && let Err(e) = index.save(&cache)
    {
        tracing::warn!(error = %e, "could not cache the file index");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_saveslot_writes_for_itself_is_not_a_change() {
        let root = std::path::Path::new("/w");
        assert!(own_write(root, &root.join(".saveslot/local/index.json")));
        assert!(own_write(
            root,
            &root.join(".saveslot/local/index.json.tmp")
        ));
        assert!(!own_write(root, &root.join(".saveslot/workspace.toml")));
        assert!(!own_write(root, &root.join(".git/index")));
    }
}
