//! The background task board (roadmap §6.6): what is queued, running and finished, with progress,
//! rate and ETA. Pure bookkeeping with no threads or UI: the app's `TaskManager` owns a board,
//! features (export today) register work on it and report progress, and the Background Tasks window
//! only reads it.

use std::time::{Duration, Instant};

/// How many finished tasks the board keeps.
pub const KEEP_FINISHED: usize = 50;

/// How many log lines a task keeps; older ones are dropped (a verbose `pg_dump` of a large
/// database prints one line per object).
pub const KEEP_LOG_LINES: usize = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TaskKind {
    Export,
    Import,
    Copy,
    Dump,
    Restore,
    Script,
    TestData,
    Maintenance,
    /// A program of the user's own.
    Tool,
}

impl TaskKind {
    pub fn label(self) -> &'static str {
        match self {
            TaskKind::Export => "Export",
            TaskKind::Import => "Import",
            TaskKind::Copy => "Copy",
            TaskKind::Dump => "Dump",
            TaskKind::Restore => "Restore",
            TaskKind::Script => "Script",
            TaskKind::TestData => "Test data",
            TaskKind::Maintenance => "Maintenance",
            TaskKind::Tool => "Tool",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskState {
    /// Waiting for a free session ("Waiting for session").
    Queued,
    Running,
    Done,
    Failed(String),
    Cancelled,
}

impl TaskState {
    /// Queued or running: the task still needs the app to stay open.
    pub fn is_active(&self) -> bool {
        matches!(self, TaskState::Queued | TaskState::Running)
    }
}

/// How far a task is. `total` is `None` when it cannot be known (an export streams an unknown
/// number of rows).
#[derive(Debug, Clone, PartialEq)]
pub struct Progress {
    pub done: u64,
    pub total: Option<u64>,
    pub unit: &'static str,
}

impl Progress {
    /// 0.0–1.0, when the total is known and not zero.
    pub fn fraction(&self) -> Option<f32> {
        let total = self.total.filter(|t| *t > 0)?;
        Some((self.done as f32 / total as f32).clamp(0.0, 1.0))
    }
}

#[derive(Debug, Clone)]
pub struct TaskRecord {
    pub id: u64,
    pub kind: TaskKind,
    pub title: String,
    /// One line about what the task works on.
    pub detail: String,
    pub state: TaskState,
    pub progress: Progress,
    /// When it was added to the board.
    pub queued_at: Instant,
    /// When it began running (it may have waited in the queue first).
    pub started_at: Option<Instant>,
    pub finished_at: Option<Instant>,
    /// Extra output kept for "Show log" (a failure's message, the file written…).
    pub log: Vec<String>,
}

impl TaskRecord {
    /// Time spent running (not queued); frozen once finished.
    pub fn elapsed(&self, now: Instant) -> Duration {
        match (self.started_at, self.finished_at) {
            (Some(s), Some(f)) => f.saturating_duration_since(s),
            (Some(s), None) => now.saturating_duration_since(s),
            _ => Duration::ZERO,
        }
    }

    /// Units per second so far.
    pub fn rate(&self, now: Instant) -> f64 {
        let s = self.elapsed(now).as_secs_f64();
        if s > 0.0 {
            self.progress.done as f64 / s
        } else {
            0.0
        }
    }

    /// Time left, when the total is known and some progress was made.
    pub fn eta(&self, now: Instant) -> Option<Duration> {
        if self.state != TaskState::Running {
            return None;
        }
        let total = self.progress.total?;
        let rate = self.rate(now);
        if rate <= 0.0 || self.progress.done >= total {
            return None;
        }
        Some(Duration::from_secs_f64(
            (total - self.progress.done) as f64 / rate,
        ))
    }
}

#[derive(Debug, Default)]
pub struct TaskBoard {
    pub tasks: Vec<TaskRecord>,
    next_id: u64,
}

impl TaskBoard {
    /// Add a task, queued. Returns its id.
    pub fn add(
        &mut self,
        kind: TaskKind,
        title: impl Into<String>,
        detail: impl Into<String>,
        unit: &'static str,
        now: Instant,
    ) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.tasks.push(TaskRecord {
            id,
            kind,
            title: title.into(),
            detail: detail.into(),
            state: TaskState::Queued,
            progress: Progress {
                done: 0,
                total: None,
                unit,
            },
            queued_at: now,
            started_at: None,
            finished_at: None,
            log: Vec::new(),
        });
        id
    }

    pub fn get(&self, id: u64) -> Option<&TaskRecord> {
        self.tasks.iter().find(|t| t.id == id)
    }

    fn get_mut(&mut self, id: u64) -> Option<&mut TaskRecord> {
        self.tasks.iter_mut().find(|t| t.id == id)
    }

    /// Queued → running. Does nothing for a task that already started or finished.
    pub fn start(&mut self, id: u64, now: Instant) {
        if let Some(t) = self.get_mut(id).filter(|t| t.state == TaskState::Queued) {
            t.state = TaskState::Running;
            t.started_at = Some(now);
        }
    }

    pub fn set_progress(&mut self, id: u64, done: u64, total: Option<u64>) {
        if let Some(t) = self.get_mut(id).filter(|t| t.state.is_active()) {
            t.progress.done = done;
            t.progress.total = total;
        }
    }

    pub fn log(&mut self, id: u64, line: impl Into<String>) {
        if let Some(t) = self.get_mut(id) {
            if t.log.len() >= KEEP_LOG_LINES {
                t.log.drain(..t.log.len() + 1 - KEEP_LOG_LINES);
            }
            t.log.push(line.into());
        }
    }

    /// End a task with `state` (`Done`, `Failed` or `Cancelled`). A task that already ended keeps its
    /// first outcome. Old finished tasks beyond [`KEEP_FINISHED`] are dropped.
    pub fn finish(&mut self, id: u64, state: TaskState, now: Instant) {
        debug_assert!(!state.is_active(), "finish needs an end state");
        if let Some(t) = self.get_mut(id).filter(|t| t.state.is_active()) {
            if let TaskState::Failed(m) = &state {
                t.log.push(m.clone());
            }
            t.state = state;
            t.started_at.get_or_insert(now);
            t.finished_at = Some(now);
        }
        self.prune();
    }

    fn prune(&mut self) {
        let finished = self.tasks.iter().filter(|t| !t.state.is_active()).count();
        let mut drop_n = finished.saturating_sub(KEEP_FINISHED);
        self.tasks.retain(|t| {
            if drop_n > 0 && !t.state.is_active() {
                drop_n -= 1;
                false
            } else {
                true
            }
        });
    }

    /// Remove every finished task from the board.
    pub fn clear_finished(&mut self) {
        self.tasks.retain(|t| t.state.is_active());
    }

    pub fn running(&self) -> usize {
        self.count(|s| *s == TaskState::Running)
    }

    pub fn queued(&self) -> usize {
        self.count(|s| *s == TaskState::Queued)
    }

    /// Queued and running tasks.
    pub fn active(&self) -> usize {
        self.count(TaskState::is_active)
    }

    fn count(&self, f: impl Fn(&TaskState) -> bool) -> usize {
        self.tasks.iter().filter(|t| f(&t.state)).count()
    }

    /// The oldest queued task of `kind`, when fewer than `limit` of that kind are running: the one
    /// to start next.
    pub fn next_to_start(&self, kind: TaskKind, limit: usize) -> Option<u64> {
        let running = self
            .tasks
            .iter()
            .filter(|t| t.kind == kind && t.state == TaskState::Running)
            .count();
        if running >= limit {
            return None;
        }
        self.tasks
            .iter()
            .find(|t| t.kind == kind && t.state == TaskState::Queued)
            .map(|t| t.id)
    }

    /// Overall progress of the running tasks with a known total, for the status bar. `None` when
    /// nothing running can say how far along it is.
    pub fn aggregate_fraction(&self) -> Option<f32> {
        let known: Vec<f32> = self
            .tasks
            .iter()
            .filter(|t| t.state == TaskState::Running)
            .filter_map(|t| t.progress.fraction())
            .collect();
        (!known.is_empty()).then(|| known.iter().sum::<f32>() / known.len() as f32)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_long_log_keeps_its_latest_lines() {
        let mut b = TaskBoard::default();
        let id = b.add(TaskKind::Dump, "x", "", "lines", Instant::now());
        for i in 0..KEEP_LOG_LINES + 10 {
            b.log(id, i.to_string());
        }
        let log = &b.get(id).unwrap().log;
        assert_eq!(log.len(), KEEP_LOG_LINES);
        assert_eq!(log[0], "10");
    }

    use super::*;

    fn at(s: u64, base: Instant) -> Instant {
        base + Duration::from_secs(s)
    }

    #[test]
    fn a_task_goes_from_queued_to_running_to_done_and_keeps_its_first_outcome() {
        let t0 = Instant::now();
        let mut b = TaskBoard::default();
        let id = b.add(TaskKind::Export, "orders", "public.orders", "rows", t0);
        assert_eq!((b.queued(), b.running(), b.active()), (1, 0, 1));
        assert_eq!(
            b.get(id).unwrap().elapsed(at(5, t0)),
            Duration::ZERO,
            "queued time is not run time"
        );
        b.start(id, at(2, t0));
        b.set_progress(id, 500, None);
        assert_eq!((b.queued(), b.running()), (0, 1));
        b.finish(id, TaskState::Done, at(12, t0));
        b.finish(id, TaskState::Failed("late".into()), at(13, t0));
        let t = b.get(id).unwrap();
        assert_eq!(t.state, TaskState::Done);
        assert_eq!(
            t.elapsed(at(99, t0)),
            Duration::from_secs(10),
            "frozen at the end"
        );
        assert!(t.log.is_empty());
        b.set_progress(id, 1, None);
        assert_eq!(
            b.get(id).unwrap().progress.done,
            500,
            "a finished task is not updated"
        );
    }

    #[test]
    fn rate_and_eta_need_progress_and_a_known_total() {
        let t0 = Instant::now();
        let mut b = TaskBoard::default();
        let id = b.add(TaskKind::Export, "x", "", "rows", t0);
        b.start(id, t0);
        assert_eq!(b.get(id).unwrap().eta(at(10, t0)), None, "no progress yet");
        b.set_progress(id, 100, None);
        assert_eq!(b.get(id).unwrap().eta(at(10, t0)), None, "unknown total");
        b.set_progress(id, 100, Some(1_000));
        let t = b.get(id).unwrap();
        assert!((t.rate(at(10, t0)) - 10.0).abs() < 1e-9);
        assert_eq!(t.eta(at(10, t0)), Some(Duration::from_secs(90)));
        b.set_progress(id, 1_000, Some(1_000));
        assert_eq!(b.get(id).unwrap().eta(at(10, t0)), None, "nothing left");
    }

    #[test]
    fn at_most_limit_tasks_run_and_the_oldest_queued_starts_next() {
        let t0 = Instant::now();
        let mut b = TaskBoard::default();
        let ids: Vec<u64> = (0..4)
            .map(|i| b.add(TaskKind::Export, format!("t{i}"), "", "rows", t0))
            .collect();
        assert_eq!(b.next_to_start(TaskKind::Export, 2), Some(ids[0]));
        b.start(ids[0], t0);
        b.start(ids[1], t0);
        assert_eq!(
            b.next_to_start(TaskKind::Export, 2),
            None,
            "both slots are taken"
        );
        b.finish(ids[0], TaskState::Cancelled, t0);
        assert_eq!(
            b.next_to_start(TaskKind::Export, 2),
            Some(ids[2]),
            "first in, first out"
        );
    }

    #[test]
    fn only_the_newest_fifty_finished_tasks_are_kept_and_active_ones_never_dropped() {
        let t0 = Instant::now();
        let mut b = TaskBoard::default();
        let waiting = b.add(TaskKind::Export, "waiting", "", "rows", t0);
        for i in 0..60 {
            let id = b.add(TaskKind::Export, format!("t{i}"), "", "rows", t0);
            b.start(id, t0);
            b.finish(id, TaskState::Done, t0);
        }
        let finished: Vec<_> = b.tasks.iter().filter(|t| !t.state.is_active()).collect();
        assert_eq!(finished.len(), KEEP_FINISHED);
        assert_eq!(
            finished[0].title, "t10",
            "the oldest finished ones went first"
        );
        assert!(b.get(waiting).is_some());
        b.clear_finished();
        assert_eq!(b.tasks.len(), 1);
    }

    #[test]
    fn a_failure_is_logged_and_the_aggregate_averages_known_totals_only() {
        let t0 = Instant::now();
        let mut b = TaskBoard::default();
        let a = b.add(TaskKind::Export, "a", "", "rows", t0);
        let c = b.add(TaskKind::Export, "c", "", "rows", t0);
        let unknown = b.add(TaskKind::Export, "u", "", "rows", t0);
        for id in [a, c, unknown] {
            b.start(id, t0);
        }
        assert_eq!(b.aggregate_fraction(), None);
        b.set_progress(a, 50, Some(100));
        b.set_progress(c, 100, Some(100));
        b.set_progress(unknown, 7, None);
        assert_eq!(b.aggregate_fraction(), Some(0.75));
        b.finish(c, TaskState::Failed("disk full".into()), t0);
        assert_eq!(b.get(c).unwrap().log, ["disk full"]);
        assert_eq!(b.aggregate_fraction(), Some(0.5));
    }
}
