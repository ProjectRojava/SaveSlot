//! Export tasks: each export runs on its own ephemeral session (design §6.4) so browsing stays
//! responsive, streams rows into a `.partial` file from a background thread, and reports progress
//! through atomics that a throttled ticker (≤ 10 updates a second) turns into UI notifications.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::{App, AppContext as _, Context, Entity, EventEmitter, Global, Task};
use saveslot_core::{
    ConnectionProfile, CoreError, ExportOptions, RowWriter, Secret, StreamEvent, writer,
};
use saveslot_pg::SessionHandle;
use saveslot_store::ExportSink;

use crate::state::AppState;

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
    pub options: ExportOptions,
    pub path: PathBuf,
    /// CockroachDB only: read a slightly stale, contention-free snapshot.
    pub snapshot: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportStatus {
    Running,
    Done,
    Failed(String),
    Cancelled,
}

impl ExportStatus {
    pub fn is_running(&self) -> bool {
        *self == ExportStatus::Running
    }
}

pub struct ExportTask {
    pub id: u64,
    pub job: ExportJob,
    pub status: ExportStatus,
    pub rows: Arc<AtomicU64>,
    pub bytes: Arc<AtomicU64>,
    pub started: Instant,
    /// Frozen when the export ends.
    pub elapsed: Option<Duration>,
    cancel: Arc<AtomicBool>,
    session: Option<SessionHandle>,
    _task: Option<Task<()>>,
}

impl ExportTask {
    pub fn rows(&self) -> u64 {
        self.rows.load(Ordering::Relaxed)
    }

    pub fn bytes(&self) -> u64 {
        self.bytes.load(Ordering::Relaxed)
    }

    pub fn elapsed(&self) -> Duration {
        self.elapsed.unwrap_or_else(|| self.started.elapsed())
    }

    /// Rows per second so far.
    pub fn rate(&self) -> f64 {
        let s = self.elapsed().as_secs_f64();
        if s > 0.0 { self.rows() as f64 / s } else { 0.0 }
    }
}

#[derive(Debug, Clone)]
pub enum ExportEvent {
    Finished { id: u64 },
}

#[derive(Default)]
pub struct ExportTasks {
    pub tasks: Vec<ExportTask>,
    next_id: u64,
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

    /// Start `job` on a new session to `profile` (already pointing at the right database).
    pub fn start(
        &mut self,
        job: ExportJob,
        profile: ConnectionProfile,
        password: Option<Secret>,
        cx: &mut Context<Self>,
    ) -> Result<u64, String> {
        if self.running() >= MAX_CONCURRENT_EXPORTS {
            return Err(format!(
                "{MAX_CONCURRENT_EXPORTS} exports are already running. Wait for one to finish or cancel it."
            ));
        }
        let id = self.next_id;
        self.next_id += 1;
        let (rows, bytes) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
        let cancel = Arc::new(AtomicBool::new(false));
        let runtime = cx.global::<AppState>().runtime.clone();

        // Create the file first: a bad destination fails here, before any connection is made.
        let sink = ExportSink::create(&job.path, bytes.clone())
            .map_err(|e| format!("Cannot write {}: {e}", job.path.display()))?;

        let (j, r2, c2) = (job.clone(), rows.clone(), cancel.clone());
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
        self.tasks.push(ExportTask {
            id,
            job,
            status: ExportStatus::Running,
            rows,
            bytes,
            started: Instant::now(),
            elapsed: None,
            cancel,
            session: None,
            _task: Some(task),
        });
        self.ensure_ticker(cx);
        cx.notify();
        Ok(id)
    }

    /// Stop an export: the statement is cancelled on the server and the partial file is removed.
    pub fn cancel(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(t) = self
            .tasks
            .iter()
            .find(|t| t.id == id && t.status.is_running())
        else {
            return;
        };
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

    /// Remove finished tasks from the list.
    pub fn clear_finished(&mut self, cx: &mut Context<Self>) {
        self.tasks.retain(|t| t.status.is_running());
        cx.notify();
    }

    fn finish(&mut self, id: u64, outcome: Outcome, cx: &mut Context<Self>) {
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
            t.elapsed = Some(t.started.elapsed());
            crate::perf::since("export", t.started);
            t.status = match outcome {
                Outcome::Done => ExportStatus::Done,
                Outcome::Cancelled => ExportStatus::Cancelled,
                Outcome::Failed(m) => ExportStatus::Failed(m),
            };
            t.session = None;
            t._task = None;
        }
        cx.emit(ExportEvent::Finished { id });
        cx.notify();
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
    let mut stream = match session.stream(&job.sql, BATCH_ROWS, job.snapshot).await {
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
