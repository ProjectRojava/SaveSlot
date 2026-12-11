//! Export tasks: each export runs on its own ephemeral session (design §6.4) so browsing stays
//! responsive, streams rows into a `.partial` file from a background thread, and reports progress
//! through atomics that a throttled ticker (≤ 10 updates a second) turns into UI notifications.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::{App, AppContext as _, Context, Entity, EventEmitter, Global, Task};
use saveslot_core::tasks::{KEEP_FINISHED, TaskKind, TaskState};
use saveslot_core::{
    ConnectionProfile, CoreError, ExportOptions, RowWriter, Secret, StreamEvent, writer,
};
use saveslot_pg::SessionHandle;
use saveslot_store::ExportSink;

use crate::state::AppState;
use crate::task_manager::{NewTask, TaskManager};

/// Concurrent exports allowed; each holds one extra connection for its whole run.
pub const MAX_CONCURRENT_EXPORTS: usize = 2;
/// Rows per batch handed from the driver to the writer.
const BATCH_ROWS: usize = 5_000;
/// Progress is published at most this often.
const TICK: Duration = Duration::from_millis(150);

#[derive(Debug, Clone)]
pub struct ExportJob {
    /// Short name for lists and notifications ("public.orders", "query").
    pub title: String,
    /// One line describing what is exported ("Table public.orders, filter: status = 'open'").
    pub scope: String,
    pub sql: String,
    /// Text values bound to `$1`, `$2`, … in `sql`.
    pub params: Vec<String>,
    pub options: ExportOptions,
    pub path: PathBuf,
    /// CockroachDB only: read a slightly stale, contention-free snapshot.
    pub snapshot: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportStatus {
    /// Waiting for a free slot (`MAX_CONCURRENT_EXPORTS`).
    Queued,
    Running,
    Done,
    Failed(String),
    Cancelled,
}

impl ExportStatus {
    pub fn is_running(&self) -> bool {
        *self == ExportStatus::Running
    }

    /// Queued or running: not finished yet.
    pub fn is_active(&self) -> bool {
        matches!(self, ExportStatus::Queued | ExportStatus::Running)
    }
}

pub struct ExportTask {
    pub id: u64,
    pub job: ExportJob,
    pub status: ExportStatus,
    pub rows: Arc<AtomicU64>,
    pub bytes: Arc<AtomicU64>,
    pub started: Instant,
    cancel: Arc<AtomicBool>,
    session: Option<SessionHandle>,
    /// What a queued export needs once it gets a slot.
    pending: Option<(ConnectionProfile, Option<Secret>)>,
    _task: Option<Task<()>>,
}

impl ExportTask {
    pub fn rows(&self) -> u64 {
        self.rows.load(Ordering::Relaxed)
    }

    pub fn bytes(&self) -> u64 {
        self.bytes.load(Ordering::Relaxed)
    }
}

#[derive(Debug, Clone)]
pub enum ExportEvent {
    Finished { id: u64 },
}

#[derive(Default)]
pub struct ExportTasks {
    pub tasks: Vec<ExportTask>,
    ticker: Option<Task<()>>,
}

impl EventEmitter<ExportEvent> for ExportTasks {}

struct GlobalTasks(Entity<ExportTasks>);
impl Global for GlobalTasks {}

/// How the background writer ended.
enum Outcome {
    Done,
    Cancelled,
    Failed(String),
}

impl ExportTasks {
    /// The app-wide task list (created on first use).
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<GlobalTasks>() {
            return g.0.clone();
        }
        let e = cx.new(|_| ExportTasks::default());
        cx.set_global(GlobalTasks(e.clone()));
        e
    }

    pub fn running(&self) -> usize {
        self.tasks.iter().filter(|t| t.status.is_running()).count()
    }

    pub fn get(&self, id: u64) -> Option<&ExportTask> {
        self.tasks.iter().find(|t| t.id == id)
    }

    /// Queue `job` on a new session to `profile` (already pointing at the right database). It starts
    /// at once when a slot is free; otherwise it waits and the next finishing export starts it.
    pub fn start(
        &mut self,
        job: ExportJob,
        profile: ConnectionProfile,
        password: Option<Secret>,
        cx: &mut Context<Self>,
    ) -> Result<u64, String> {
        let (rows, bytes) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
        let cancel = Arc::new(AtomicBool::new(false));
        // The cancel hook needs the id the manager hands out, so it reads it through a cell.
        let id_cell = Rc::new(Cell::new(0));
        let (weak, cell) = (cx.weak_entity(), id_cell.clone());
        let id = TaskManager::global(cx).update(cx, |m, cx| {
            m.register(
                NewTask {
                    kind: TaskKind::Export,
                    title: job.title.clone(),
                    detail: job.scope.clone(),
                    unit: "rows",
                    result: Some(job.path.clone()),
                },
                move |cx| {
                    if let Some(tasks) = weak.upgrade() {
                        tasks.update(cx, |t, cx| t.cancel(cell.get(), cx));
                    }
                },
                cx,
            )
        });
        id_cell.set(id);
        self.tasks.push(ExportTask {
            id,
            job,
            status: ExportStatus::Queued,
            rows,
            bytes,
            started: Instant::now(),
            cancel,
            session: None,
            pending: Some((profile, password)),
            _task: None,
        });
        if self.running() < MAX_CONCURRENT_EXPORTS {
            // A bad destination is reported to the caller, not left as a failed row.
            if let Err(e) = self.launch(id, cx) {
                self.tasks.retain(|t| t.id != id);
                TaskManager::global(cx)
                    .update(cx, |m, cx| m.finish(id, TaskState::Failed(e.clone()), cx));
                return Err(e);
            }
        }
        self.ensure_ticker(cx);
        cx.notify();
        Ok(id)
    }

    /// Open the file and the session for a queued export and run it.
    fn launch(&mut self, id: u64, cx: &mut Context<Self>) -> Result<(), String> {
        let runtime = cx.global::<AppState>().runtime.clone();
        let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) else {
            return Ok(());
        };
        let Some((profile, password)) = t.pending.take() else {
            return Ok(());
        };
        // Create the file first: a bad destination fails here, before any connection is made.
        let sink = ExportSink::create(&t.job.path, t.bytes.clone())
            .map_err(|e| format!("Cannot write {}: {e}", t.job.path.display()))?;
        t.status = ExportStatus::Running;
        t.started = Instant::now();
        let (j, r2, c2) = (t.job.clone(), t.rows.clone(), t.cancel.clone());
        let task = cx.spawn(async move |this, cx| {
            // Connect on the driver runtime (executor-agnostic future).
            let session = match SessionHandle::connect(&runtime, &profile, password).await {
                Ok(s) => s,
                Err(e) => {
                    drop(sink);
                    this.update(cx, |t, cx| t.finish(id, Outcome::Failed(e.to_string()), cx))
                        .ok();
                    return;
                }
            };
            this.update(cx, |t, _| {
                if let Some(task) = t.tasks.iter_mut().find(|x| x.id == id) {
                    task.session = Some(session.clone());
                }
            })
            .ok();
            let s2 = session.clone();
            let outcome = cx
                .background_spawn(async move { run_export(&s2, &j, sink, r2, c2).await })
                .await;
            session.close();
            this.update(cx, |t, cx| t.finish(id, outcome, cx)).ok();
        });
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
            t._task = Some(task);
        }
        TaskManager::global(cx).update(cx, |m, cx| m.start(id, cx));
        Ok(())
    }

    /// Stop an export: the statement is cancelled on the server and the partial file is removed.
    /// A queued export simply never starts.
    pub fn cancel(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) else {
            return;
        };
        match t.status {
            ExportStatus::Queued => {
                t.pending = None;
                self.settle(id, Outcome::Cancelled, cx);
            }
            ExportStatus::Running => {
                t.cancel.store(true, Ordering::SeqCst);
                if let Some(s) = t.session.clone() {
                    let rt = cx.global::<AppState>().runtime.clone();
                    cx.background_spawn(async move {
                        let _ = s.cancel_until_idle(&rt, Duration::from_secs(10)).await;
                    })
                    .detach();
                }
                cx.notify();
            }
            _ => {}
        }
    }

    /// Record how an export ended (for the list, the manager and the notification).
    fn settle(&mut self, id: u64, outcome: Outcome, cx: &mut Context<Self>) {
        let state = match &outcome {
            Outcome::Done => TaskState::Done,
            Outcome::Cancelled => TaskState::Cancelled,
            Outcome::Failed(m) => TaskState::Failed(m.clone()),
        };
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
            if t.status == ExportStatus::Running {
                crate::perf::since("export", t.started);
            }
            t.status = match outcome {
                Outcome::Done => ExportStatus::Done,
                Outcome::Cancelled => ExportStatus::Cancelled,
                Outcome::Failed(m) => ExportStatus::Failed(m),
            };
            t.session = None;
            t._task = None;
            let rows = t.rows();
            TaskManager::global(cx).update(cx, |m, cx| {
                m.set_progress(id, rows, None, cx);
                m.finish(id, state, cx);
            });
        }
        // Keep the list bounded: drop the oldest finished exports.
        let finished = self.tasks.iter().filter(|t| !t.status.is_active()).count();
        for _ in KEEP_FINISHED..finished {
            if let Some(i) = self.tasks.iter().position(|t| !t.status.is_active()) {
                self.tasks.remove(i);
            }
        }
        cx.emit(ExportEvent::Finished { id });
        cx.notify();
    }

    fn finish(&mut self, id: u64, outcome: Outcome, cx: &mut Context<Self>) {
        self.settle(id, outcome, cx);
        // A slot is free: start what was waiting.
        while self.running() < MAX_CONCURRENT_EXPORTS {
            let Some(next) = self
                .tasks
                .iter()
                .find(|t| t.status == ExportStatus::Queued)
                .map(|t| t.id)
            else {
                break;
            };
            if let Err(e) = self.launch(next, cx) {
                self.settle(next, Outcome::Failed(e), cx);
            }
        }
    }

    /// While anything runs, publish progress a few times a second (never per row or batch).
    fn ensure_ticker(&mut self, cx: &mut Context<Self>) {
        if self.ticker.is_some() {
            return;
        }
        self.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let keep = this
                    .update(cx, |t, cx| {
                        let running = t.running() > 0;
                        if running {
                            let manager = TaskManager::global(cx);
                            manager.update(cx, |m, cx| {
                                for x in t.tasks.iter().filter(|x| x.status.is_running()) {
                                    m.set_progress(x.id, x.rows(), None, cx);
                                }
                            });
                            cx.notify();
                        } else {
                            t.ticker = None;
                        }
                        running
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        }));
    }
}

/// The streaming loop: read batches from the driver and feed them to the writer. Runs on a
/// background thread; every blocking call is a file write.
async fn run_export(
    session: &SessionHandle,
    job: &ExportJob,
    sink: ExportSink,
    rows: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
) -> Outcome {
    let mut stream = match session
        .stream(&job.sql, job.params.clone(), BATCH_ROWS, job.snapshot)
        .await
    {
        Ok(s) => s,
        Err(e) => return Outcome::Failed(e.to_string()),
    };
    let mut out: Option<Box<dyn RowWriter + Send + '_>> = None;
    // The writer owns the sink; keep a way to commit it afterwards.
    let shared = Arc::new(std::sync::Mutex::new(Some(sink)));
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Outcome::Cancelled;
        }
        match stream.next().await {
            StreamEvent::Columns(cols) => {
                let mut w = writer(SharedSink(shared.clone()), &job.options);
                if let Err(e) = w.begin(&cols) {
                    return Outcome::Failed(format!("write failed: {e}"));
                }
                out = Some(w);
            }
            StreamEvent::Rows(batch) => {
                let Some(w) = out.as_mut() else {
                    return Outcome::Failed("the server sent rows before the columns".into());
                };
                if let Err(e) = w.write_rows(&batch) {
                    return Outcome::Failed(format!("write failed: {e}"));
                }
                rows.fetch_add(batch.len() as u64, Ordering::Relaxed);
            }
            StreamEvent::Done => break,
            StreamEvent::Failed(e) => {
                // A cancel surfaces as 57014 from the server; report it as the user's cancel.
                if cancel.load(Ordering::SeqCst) {
                    return Outcome::Cancelled;
                }
                return Outcome::Failed(describe_failure(&e));
            }
        }
    }
    let Some(mut w) = out else {
        return Outcome::Failed("the statement returned no columns".into());
    };
    if let Err(e) = w.finish() {
        return Outcome::Failed(format!("write failed: {e}"));
    }
    drop(w);
    // `take` leaves None, so a failure above (which returns early) drops the sink and removes the partial file.
    let sink = shared.lock().unwrap_or_else(|e| e.into_inner()).take();
    match sink.map(ExportSink::commit) {
        Some(Ok(())) => Outcome::Done,
        Some(Err(e)) => Outcome::Failed(format!("could not finish the file: {e}")),
        None => Outcome::Failed("the output file was lost".into()),
    }
}

/// A shared handle on the sink so the file can be committed after the writer is dropped.
struct SharedSink(Arc<std::sync::Mutex<Option<ExportSink>>>);

impl std::io::Write for SharedSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self.0.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            Some(s) => s.write(buf),
            None => Err(std::io::ErrorKind::BrokenPipe.into()),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self.0.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            Some(s) => s.flush(),
            None => Ok(()),
        }
    }
}

fn describe_failure(e: &CoreError) -> String {
    match e {
        CoreError::Db(d) => format!("{} (SQLSTATE {})", d.message, d.sqlstate),
        other => other.to_string(),
    }
}

/// `1.2 MB`, `850 KB`, … for progress lines.
pub fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u + 1 < UNITS.len() {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

/// `1m 05s`, `42s`, `0.8s`.
pub fn human_duration(d: Duration) -> String {
    let s = d.as_secs_f64();
    if s < 10.0 {
        format!("{s:.1}s")
    } else if s < 60.0 {
        format!("{}s", s as u64)
    } else {
        format!("{}m {:02}s", s as u64 / 60, s as u64 % 60)
    }
}

/// A file name that is safe on every platform: `public.orders` → `public.orders.csv`.
pub fn suggested_file_name(title: &str, ext: &str) -> String {
    let stem: String = title
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let stem = stem.trim_matches('_');
    format!("{}.{ext}", if stem.is_empty() { "export" } else { stem })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_units() {
        assert_eq!(human_bytes(10), "10 B");
        assert_eq!(human_bytes(1536), "1.5 KB");
        assert_eq!(human_bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(human_duration(Duration::from_millis(800)), "0.8s");
        assert_eq!(human_duration(Duration::from_secs(65)), "1m 05s");
    }

    #[test]
    fn file_names_are_portable() {
        assert_eq!(
            suggested_file_name("public.orders", "csv"),
            "public.orders.csv"
        );
        assert_eq!(suggested_file_name("a/b:c d", "json"), "a_b_c_d.json");
        assert_eq!(suggested_file_name("???", "csv"), "export.csv");
    }
}
