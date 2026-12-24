//! Watching folders for changes, with polling where the system cannot watch (no watches left,
//! network drives).

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use notify::{Config, Event, PollWatcher, RecursiveMode};

const POLL: Duration = Duration::from_secs(3);

pub struct Watcher {
    changes: Receiver<PathBuf>,
    /// Watching stops when this is dropped.
    _watcher: Option<Box<dyn notify::Watcher + Send>>,
    fallback: Option<String>,
}

fn handler(
    changes: Sender<PathBuf>,
    roots: Vec<PathBuf>,
) -> impl FnMut(notify::Result<Event>) + Send + 'static {
    move |event| {
        let Ok(event) = event else { return };
        // Reading a file is not a change.
        if event.kind.is_access() {
            return;
        }
        let paths = if event.need_rescan() {
            roots.clone()
        } else {
            event.paths
        };
        for path in paths {
            // Nobody listens any more: nothing to do.
            let _ = changes.send(path);
        }
    }
}

fn watch(watcher: &mut dyn notify::Watcher, roots: &[PathBuf]) -> notify::Result<()> {
    roots
        .iter()
        .try_for_each(|root| watcher.watch(root, RecursiveMode::Recursive))
}

fn config() -> Config {
    Config::default().with_follow_symlinks(false)
}

impl Watcher {
    /// Watch `roots` and everything under them. Setting this up reads the whole tree: call it
    /// off the UI thread.
    pub fn start(roots: &[PathBuf]) -> Watcher {
        let (tx, changes) = channel();
        let native = <notify::RecommendedWatcher as notify::Watcher>::new(
            handler(tx, roots.to_vec()),
            config(),
        )
        .and_then(|mut w| watch(&mut w, roots).map(|()| w));
        match native {
            Ok(watcher) => Watcher {
                changes,
                _watcher: Some(Box::new(watcher)),
                fallback: None,
            },
            Err(e) => Self::polling(roots, POLL, e.to_string()),
        }
    }

    pub(crate) fn polling(roots: &[PathBuf], every: Duration, why: String) -> Watcher {
        let (tx, changes) = channel();
        let watcher = PollWatcher::new(
            handler(tx, roots.to_vec()),
            config().with_poll_interval(every),
        )
        .and_then(|mut w| watch(&mut w, roots).map(|()| w));
        Watcher {
            changes,
            _watcher: match watcher {
                Ok(w) => Some(Box::new(w)),
                Err(e) => {
                    tracing::warn!(error = %e, "could not watch the workspace");
                    None
                }
            },
            fallback: Some(why),
        }
    }

    /// The paths that changed since the last call, each once.
    pub fn drain(&self) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = self.changes.try_iter().collect();
        out.sort();
        out.dedup();
        out
    }

    /// Why it polls instead of watching.
    pub fn fallback(&self) -> Option<&str> {
        self.fallback.as_deref()
    }
}
