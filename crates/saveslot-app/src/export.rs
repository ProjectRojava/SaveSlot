//! Export tasks: each export runs on its own ephemeral session (design §6.4) so browsing stays
//! responsive, streams rows through the transfer pipeline (ADR-049) into a `.partial` file (or a
//! bounded buffer for the clipboard), and reports progress through atomics that a throttled ticker
//! (≤ 10 updates a second) turns into UI notifications.

use crate::i18n::t;
use saveslot_core::timing::ActionTag;
use std::cell::Cell;
use std::io::{self, Write};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui_kit::{App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, Global, Task};
use saveslot_core::tasks::{KEEP_FINISHED, TaskKind, TaskState};
use saveslot_core::{ConnectionProfile, CoreError, RelationRef, Secret, dialect_for};
use saveslot_pg::SessionHandle;
use saveslot_store::ExportSink;
use saveslot_transfer::{
    BATCH_ROWS, Compression, Control, ExportOptions, FileSink, SqlKind, TransferError,
    export_stream,
};

use crate::state::AppState;
use crate::task_manager::{NewTask, TaskManager};

/// Concurrent exports allowed; each holds one extra connection for its whole run.
pub const MAX_CONCURRENT_EXPORTS: usize = 2;
/// Progress is published at most this often.
const TICK: Duration = Duration::from_millis(150);
/// The most an export to the clipboard may produce; larger results belong in a file.
pub const CLIPBOARD_LIMIT: usize = 8 * 1024 * 1024;

/// Where an export's output goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportTarget {
    File(PathBuf),
    /// Text formats only, up to [`CLIPBOARD_LIMIT`] bytes.
    Clipboard,
}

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
    pub compression: Compression,
    pub target: ExportTarget,
    /// The table exported, when it is one: SQL formats take their table name and key from it
    /// unless the options already name them.
    pub relation: Option<RelationRef>,
    /// Open the folder in the file manager when this export (and the others started with it)
    /// is done.
    pub reveal: bool,
    /// CockroachDB only: read a slightly stale, contention-free snapshot.
    pub snapshot: bool,
}

impl ExportJob {
    pub fn path(&self) -> Option<&PathBuf> {
        match &self.target {
            ExportTarget::File(p) => Some(p),
            ExportTarget::Clipboard => None,
        }
    }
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
    /// The finished text of a clipboard export.
    clip: Arc<Mutex<Option<Vec<u8>>>>,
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
                    result: job.path().cloned(),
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
            clip: Arc::new(Mutex::new(None)),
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
        let sink = match &t.job.target {
            ExportTarget::File(path) => Sink::File(
                ExportSink::create(path, t.bytes.clone())
                    .map_err(|e| format!("Cannot write {}: {e}", path.display()))?,
            ),
            ExportTarget::Clipboard => Sink::Clipboard(ClipBuffer {
                buf: Vec::new(),
                bytes: t.bytes.clone(),
                slot: t.clip.clone(),
            }),
        };
        t.status = ExportStatus::Running;
        t.started = Instant::now();
        let (j, r2, c2) = (t.job.clone(), t.rows.clone(), t.cancel.clone());
        let task = cx.spawn(async move |this, cx| {
            // Connect on the driver runtime (executor-agnostic future).
            let session = match crate::op_log::connect_in(
                &runtime,
                &profile,
                password,
                &ActionTag::new(t!("action-export")),
            )
            .await
            {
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
        let done = matches!(outcome, Outcome::Done);
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
            if t.status == ExportStatus::Running {
                crate::perf::since("export", t.started);
            }
            let clip = t.clip.lock().ok().and_then(|mut c| c.take());
            if done && let Some(bytes) = clip {
                cx.write_to_clipboard(ClipboardItem::new_string(
                    String::from_utf8_lossy(&bytes).into_owned(),
                ));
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
        if done {
            self.reveal_when_all_done(id, cx);
        }
        cx.emit(ExportEvent::Finished { id });
        cx.notify();
    }

    /// Open the folder of a finished export that asked for it, once no other export writing to
    /// the same folder is still going (a multi-table export opens it once, at the end).
    fn reveal_when_all_done(&self, id: u64, cx: &mut Context<Self>) {
        let Some(path) = self
            .get(id)
            .filter(|t| t.job.reveal)
            .and_then(|t| t.job.path())
        else {
            return;
        };
        let folder = path.parent().map(PathBuf::from).unwrap_or_default();
        let others = self.tasks.iter().any(|t| {
            t.id != id
                && t.status.is_active()
                && t.job.reveal
                && t.job.path().and_then(|p| p.parent()) == Some(folder.as_path())
        });
        if !others {
            cx.reveal_path(path);
        }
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

/// Where the pipeline writes: the export file, or a bounded buffer for the clipboard.
enum Sink {
    File(ExportSink),
    Clipboard(ClipBuffer),
}

impl Write for Sink {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        match self {
            Sink::File(f) => f.write(b),
            Sink::Clipboard(c) => c.write(b),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Sink::File(f) => f.flush(),
            Sink::Clipboard(_) => Ok(()),
        }
    }
}

impl Sink {
    fn commit(self) -> io::Result<()> {
        match self {
            Sink::File(f) => f.commit(),
            Sink::Clipboard(c) => {
                if let Ok(mut slot) = c.slot.lock() {
                    *slot = Some(c.buf);
                }
                Ok(())
            }
        }
    }
}

struct ClipBuffer {
    buf: Vec<u8>,
    bytes: Arc<AtomicU64>,
    slot: Arc<Mutex<Option<Vec<u8>>>>,
}

impl Write for ClipBuffer {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        if self.buf.len() + b.len() > CLIPBOARD_LIMIT {
            return Err(io::Error::other(format!(
                "the result is larger than {}, too much for the clipboard; export it to a file \
                 instead",
                human_bytes(CLIPBOARD_LIMIT as u64)
            )));
        }
        self.buf.extend_from_slice(b);
        self.bytes.fetch_add(b.len() as u64, Ordering::Relaxed);
        Ok(b.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// `["public", "orders"]` for a table, without the schema when it is the engine's default one,
/// so the SQL also runs on another engine.
pub fn target_table(rel: &RelationRef, source: saveslot_core::EngineKind) -> Vec<String> {
    if rel.schema == dialect_for(source).default_schema() {
        vec![rel.name.clone()]
    } else {
        vec![rel.schema.clone(), rel.name.clone()]
    }
}

/// Fill what a SQL export of a table needs and the dialog left to us: the table name and, for
/// `UPDATE` and upsert, the key (the table's row identity, read on the export's own session).
async fn complete_sql_options(
    session: &SessionHandle,
    job: &ExportJob,
) -> Result<ExportOptions, String> {
    let mut o = job.options.clone();
    let Some(kind) = o.format.sql_kind() else {
        return Ok(o);
    };
    let Some(rel) = &job.relation else {
        return Ok(o);
    };
    if o.sql.table.is_empty() {
        o.sql.table = target_table(rel, o.source);
    }
    if kind != SqlKind::Insert && o.sql.key.is_empty() {
        let d = session
            .describe_table(&rel.database, &rel.schema, &rel.name)
            .await
            .map_err(|e| {
                let name = rel.qualified(session.info().dialect());
                format!("could not read the key of {name}: {e}")
            })?;
        o.sql.key = d
            .row_identity
            .columns()
            .map(<[String]>::to_vec)
            .unwrap_or_default();
    }
    Ok(o)
}

/// Stream the statement into the file through the transfer pipeline: the session is read here
/// (a background-executor future), the file is written on the pipeline's own thread.
async fn run_export(
    session: &SessionHandle,
    job: &ExportJob,
    sink: Sink,
    rows: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
) -> Outcome {
    let control = Control { cancel, rows };
    let options = match complete_sql_options(session, job).await {
        Ok(o) => o,
        Err(e) => return Outcome::Failed(e),
    };
    let file = match FileSink::spawn(
        sink,
        options,
        job.compression,
        control.clone(),
        Sink::commit,
    ) {
        Ok(f) => f,
        Err(e) => return Outcome::Failed(format!("could not start writing the file: {e}")),
    };
    let mut stream = match session
        .stream(&job.sql, job.params.clone(), BATCH_ROWS, job.snapshot)
        .await
    {
        Ok(s) => s,
        Err(e) => {
            file.abort().await;
            return Outcome::Failed(e.to_string());
        }
    };
    match export_stream(&mut stream, file, &control).await {
        Ok(_) => Outcome::Done,
        Err(TransferError::Cancelled) => Outcome::Cancelled,
        Err(e) => Outcome::Failed(describe_failure(&e)),
    }
}

fn describe_failure(e: &TransferError) -> String {
    match e {
        TransferError::Source(CoreError::Db(d)) => {
            format!("{} (SQLSTATE {})", d.message, d.sqlstate)
        }
        TransferError::Source(other) => other.to_string(),
        TransferError::Write(io) => format!("write failed: {io}"),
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
