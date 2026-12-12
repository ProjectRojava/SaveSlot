//! The app-wide background task list (roadmap §6.6): a [`TaskBoard`] in a GPUI global entity.
//! Features register their work here (export today), report progress, and supply a cancel hook;
//! the status bar indicator, the Background Tasks window and the quit dialog read it. The work
//! itself stays with the feature.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::{App, AppContext as _, Context, Entity, Global};
use saveslot_core::tasks::{TaskBoard, TaskKind, TaskRecord, TaskState};

/// What a feature tells the manager about a new task.
pub struct NewTask {
    pub kind: TaskKind,
    pub title: String,
    pub detail: String,
    pub unit: &'static str,
    /// The file the task produces, for "Show in folder".
    pub result: Option<PathBuf>,
}

/// What a feature supplies besides the title: how to cancel, and what to open when it is done.
struct Hooks {
    cancel: Rc<dyn Fn(&mut App)>,
    /// The file the task produced, for "Show in folder".
    result: Option<PathBuf>,
}

#[derive(Default)]
pub struct TaskManager {
    board: TaskBoard,
    hooks: HashMap<u64, Hooks>,
}

struct GlobalManager(Entity<TaskManager>);
impl Global for GlobalManager {}

impl TaskManager {
    /// The app-wide manager (created on first use).
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<GlobalManager>() {
            return g.0.clone();
        }
        let e = cx.new(|_| TaskManager::default());
        cx.set_global(GlobalManager(e.clone()));
        e
    }

    pub fn tasks(&self) -> &[TaskRecord] {
        &self.board.tasks
    }

    pub fn active(&self) -> usize {
        self.board.active()
    }

    pub fn aggregate_fraction(&self) -> Option<f32> {
        self.board.aggregate_fraction()
    }

    /// The file a finished task wrote, if it wrote one.
    pub fn result_path(&self, id: u64) -> Option<&PathBuf> {
        self.hooks.get(&id)?.result.as_ref()
    }

    /// Titles of the queued and running tasks, for the quit dialog.
    pub fn active_titles(&self) -> Vec<String> {
        self.board
            .tasks
            .iter()
            .filter(|t| t.state.is_active())
            .map(|t| format!("{}: {}", t.kind.label(), t.title))
            .collect()
    }

    /// Add a task (queued). `cancel` stops it, whether it is queued or running.
    pub fn register(
        &mut self,
        info: NewTask,
        cancel: impl Fn(&mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> u64 {
        let id = self.board.add(
            info.kind,
            &info.title,
            &info.detail,
            info.unit,
            Instant::now(),
        );
        self.hooks.insert(
            id,
            Hooks {
                cancel: Rc::new(cancel),
                result: info.result,
            },
        );
        cx.notify();
        id
    }

    pub fn start(&mut self, id: u64, cx: &mut Context<Self>) {
        self.board.start(id, Instant::now());
        cx.notify();
    }

    pub fn set_progress(&mut self, id: u64, done: u64, total: Option<u64>, cx: &mut Context<Self>) {
        self.board.set_progress(id, done, total);
        cx.notify();
    }

    /// A line of the task's log (a tool's output), shown in the Background tasks window.
    pub fn log(&mut self, id: u64, line: String, cx: &mut Context<Self>) {
        self.board.log(id, line);
        cx.notify();
    }

    pub fn finish(&mut self, id: u64, state: TaskState, cx: &mut Context<Self>) {
        self.board.finish(id, state, Instant::now());
        // Hooks of tasks pruned from the board go with them.
        let kept: Vec<u64> = self.board.tasks.iter().map(|t| t.id).collect();
        self.hooks.retain(|id, _| kept.contains(id));
        cx.notify();
    }

    /// Ask the feature to cancel the task. A finished task is left alone.
    pub fn cancel(&mut self, id: u64, cx: &mut Context<Self>) {
        if !self.board.get(id).is_some_and(|t| t.state.is_active()) {
            return;
        }
        if let Some(h) = self.hooks.get(&id) {
            let cancel = h.cancel.clone();
            // The hook usually updates other entities (and this one): run it after this update.
            cx.defer(move |cx| cancel(cx));
        }
    }

    pub fn clear_finished(&mut self, cx: &mut Context<Self>) {
        self.board.clear_finished();
        let kept: Vec<u64> = self.board.tasks.iter().map(|t| t.id).collect();
        self.hooks.retain(|id, _| kept.contains(id));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui_kit::TestAppContext;

    use super::*;

    fn export(title: &str) -> NewTask {
        NewTask {
            kind: TaskKind::Export,
            title: title.into(),
            detail: String::new(),
            unit: "rows",
            result: None,
        }
    }

    #[gpui_kit::test]
    fn cancel_runs_the_features_hook_once_and_a_finished_task_ignores_it(cx: &mut TestAppContext) {
        let calls = Rc::new(Cell::new(0));
        let manager = cx.update(TaskManager::global);
        let c = calls.clone();
        let id = manager.update(cx, |m, cx| {
            m.register(export("orders"), move |_| c.set(c.get() + 1), cx)
        });
        manager.update(cx, |m, cx| m.start(id, cx));
        manager.update(cx, |m, cx| m.cancel(id, cx));
        cx.run_until_parked();
        assert_eq!(calls.get(), 1);
        manager.update(cx, |m, cx| m.finish(id, TaskState::Cancelled, cx));
        manager.update(cx, |m, cx| m.cancel(id, cx));
        cx.run_until_parked();
        assert_eq!(calls.get(), 1, "a finished task is not cancelled again");
        assert_eq!(manager.read_with(cx, |m, _| m.active()), 0);
    }

    #[gpui_kit::test]
    fn active_titles_name_what_would_be_lost_on_quit(cx: &mut TestAppContext) {
        let manager = cx.update(TaskManager::global);
        let (a, b) = manager.update(cx, |m, cx| {
            (
                m.register(export("a"), |_| {}, cx),
                m.register(export("b"), |_| {}, cx),
            )
        });
        manager.update(cx, |m, cx| m.start(a, cx));
        assert_eq!(
            manager.read_with(cx, |m, _| m.active_titles()),
            ["Export: a", "Export: b"]
        );
        manager.update(cx, |m, cx| m.finish(a, TaskState::Done, cx));
        assert_eq!(
            manager.read_with(cx, |m, _| m.active_titles()),
            ["Export: b"]
        );
        manager.update(cx, |m, cx| m.finish(b, TaskState::Cancelled, cx));
        manager.update(cx, |m, cx| m.clear_finished(cx));
        assert!(manager.read_with(cx, |m, _| m.tasks().is_empty()));
    }
}
