//! The open workspace's Git status (read-only, ADR-085): read off the UI thread when the folder is
//! opened, when files change and when the window is used again. One run at a time.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::{AppContext as _, Context, Task};
use saveslot_store::{GitState, GitStatus, git_status};

use super::WorkspaceState;

#[derive(Default)]
pub(super) struct Git {
    status: Option<Arc<GitStatus>>,
    /// Why the repository cannot be read.
    problem: Option<String>,
    /// Counts finished reads, so that open files know to look at `HEAD` again.
    generation: u64,
    running: Option<(Arc<AtomicBool>, Task<()>)>,
    /// Something changed while a read was going.
    again: bool,
}

impl Drop for Git {
    fn drop(&mut self) {
        if let Some((cancel, _)) = &self.running {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl WorkspaceState {
    pub(crate) fn git_status(&self) -> Option<&Arc<GitStatus>> {
        self.git.status.as_ref()
    }

    pub(crate) fn git_problem(&self) -> Option<&str> {
        self.git.problem.as_deref()
    }

    pub(crate) fn git_generation(&self) -> u64 {
        self.git.generation
    }

    /// What Git says about a file: its own entry, or that a folder above it is ignored.
    pub(crate) fn git_state(&self, path: &Path) -> Option<GitState> {
        let status = self.git.status.as_ref()?;
        status.files.get(path).copied().or_else(|| {
            path.ancestors()
                .skip(1)
                .any(|a| status.files.get(a) == Some(&GitState::Ignored))
                .then_some(GitState::Ignored)
        })
    }

    pub(crate) fn refresh_git(&mut self, cx: &mut Context<Self>) {
        if self.git.running.is_some() {
            self.git.again = true;
            return;
        }
        let root = self.open.root.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let task = cx.spawn(async move |this, cx| {
            let read = cx
                .background_spawn(async move { git_status(&root, &stop) })
                .await;
            this.update(cx, |w, cx| {
                w.git.running = None;
                w.git.generation += 1;
                let (status, problem) = match read {
                    Ok(status) => (status.map(Arc::new), None),
                    Err(e) => (None, Some(e.to_string())),
                };
                w.git.status = status;
                w.git.problem = problem;
                cx.notify();
                if std::mem::take(&mut w.git.again) {
                    w.refresh_git(cx);
                }
            })
            .ok();
        });
        self.git.running = Some((cancel, task));
    }
}
