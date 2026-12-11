//! Import tasks (Phase 13e): each import runs on a session of its own, like an export, so the
//! table being loaded never blocks browsing. The file is read on a thread and loaded through the
//! transfer pipeline (ADR-049); progress goes to the task board a few times a second, and the
//! summary (rows loaded and rejected, time, rate) is announced when it ends.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use gpui_kit::{App, AppContext as _, Context, Entity, EventEmitter, Global, Task};
use saveslot_core::load::LoadSpec;
use saveslot_core::tasks::{KEEP_FINISHED, TaskKind, TaskState};
use saveslot_core::{ConnectionProfile, Secret};
use saveslot_pg::SessionHandle;
use saveslot_transfer::import::{ColumnMap, ImportSummary, import_stream};
use saveslot_transfer::read::{ReadOptions, open};
use saveslot_transfer::{Control, ErrorPolicy, TransferError};

use crate::state::AppState;
use crate::task_manager::{NewTask, TaskManager};

const TICK: Duration = Duration::from_millis(150);

/// Everything an import needs once the wizard is done.
#[derive(Debug, Clone)]
pub struct ImportJob {
    /// The table, for lists and notifications ("public.orders").
    pub title: String,
    /// The database it loads into (refreshed in the tree when the import ends).
    pub database: String,
    pub path: PathBuf,
    pub read: ReadOptions,
    pub spec: LoadSpec,
    pub columns: Vec<ColumnMap>,
    pub policy: ErrorPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportStatus {
    Running,
    Done(ImportSummary),
    Failed(String),
    Cancelled,
}

pub struct ImportTask {
    pub id: u64,
    pub job: ImportJob,
    pub status: ImportStatus,
    pub rows: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    session: Option<SessionHandle>,
    _task: Option<Task<()>>,
}

impl ImportTask {
    pub fn rows(&self) -> u64 {
        self.rows.load(Ordering::Relaxed)
    }
}

#[derive(Debug, Clone)]
pub enum ImportEvent {
    Finished { id: u64 },
}

#[derive(Default)]
pub struct ImportTasks {
    pub tasks: Vec<ImportTask>,
    ticker: Option<Task<()>>,
}

impl EventEmitter<ImportEvent> for ImportTasks {}

struct GlobalImports(Entity<ImportTasks>);
impl Global for GlobalImports {}

impl ImportTasks {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<GlobalImports>() {
            return g.0.clone();
        }
        let e = cx.new(|_| ImportTasks::default());
        cx.set_global(GlobalImports(e.clone()));
        e
    }

    pub fn get(&self, id: u64) -> Option<&ImportTask> {
        self.tasks.iter().find(|t| t.id == id)
    }

    fn running(&self) -> usize {
        self.tasks
            .iter()
            .filter(|t| t.status == ImportStatus::Running)
            .count()
    }

    /// Run `job` on a new session to `profile` (already pointing at the right database).
    pub fn start(
        &mut self,
        job: ImportJob,
        profile: ConnectionProfile,
        password: Option<Secret>,
        cx: &mut Context<Self>,
    ) -> u64 {
        let id_cell = Rc::new(Cell::new(0));
        let (weak, cell) = (cx.weak_entity(), id_cell.clone());
        let id = TaskManager::global(cx).update(cx, |m, cx| {
            let id = m.register(
                NewTask {
                    kind: TaskKind::Import,
                    title: job.title.clone(),
                    detail: format!("from {}", job.path.display()),
                    unit: "rows",
                    result: None,
                },
                move |cx| {
                    if let Some(t) = weak.upgrade() {
                        t.update(cx, |t, cx| t.cancel(cell.get(), cx));
                    }
                },
                cx,
            );
            m.start(id, cx);
            id
        });
        id_cell.set(id);
        let rows = Arc::new(AtomicU64::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let runtime = cx.global::<AppState>().runtime.clone();
        let (j, control) = (
            job.clone(),
            Control {
                cancel: cancel.clone(),
                rows: rows.clone(),
            },
        );
        let task = cx.spawn(async move |this, cx| {
            let session = match SessionHandle::connect(&runtime, &profile, password).await {
                Ok(s) => s,
                Err(e) => {
                    this.update(cx, |t, cx| {
                        t.finish(id, ImportStatus::Failed(e.to_string()), cx)
                    })
                    .ok();
                    return;
                }
            };
            this.update(cx, |t, _| {
                if let Some(x) = t.tasks.iter_mut().find(|x| x.id == id) {
                    x.session = Some(session.clone());
                }
            })
            .ok();
            let s2 = session.clone();
            let result = cx
                .background_spawn(async move { run_import(&s2, j, &control).await })
                .await;
            session.close();
            let status = match result {
                Ok(summary) => ImportStatus::Done(summary),
                Err(TransferError::Cancelled) => ImportStatus::Cancelled,
                Err(e) => ImportStatus::Failed(describe_failure(&e)),
            };
            this.update(cx, |t, cx| t.finish(id, status, cx)).ok();
        });
        self.tasks.push(ImportTask {
            id,
            job,
            status: ImportStatus::Running,
            rows,
            cancel,
            session: None,
            _task: Some(task),
        });
        self.ensure_ticker(cx);
        cx.notify();
        id
    }

    /// Stop an import: the load is rolled back (what was committed with "commit every" stays).
    pub fn cancel(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) else {
            return;
        };
        if t.status != ImportStatus::Running {
            return;
        }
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

    fn finish(&mut self, id: u64, status: ImportStatus, cx: &mut Context<Self>) {
        let state = match &status {
            ImportStatus::Done(_) | ImportStatus::Running => TaskState::Done,
            ImportStatus::Cancelled => TaskState::Cancelled,
            ImportStatus::Failed(m) => TaskState::Failed(m.clone()),
        };
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
            t.status = status;
            t.session = None;
            t._task = None;
            let rows = t.rows();
            TaskManager::global(cx).update(cx, |m, cx| {
                m.set_progress(id, rows, None, cx);
                m.finish(id, state, cx);
            });
        }
        let finished = self
            .tasks
            .iter()
            .filter(|t| t.status != ImportStatus::Running)
            .count();
        for _ in KEEP_FINISHED..finished {
            if let Some(i) = self
                .tasks
                .iter()
                .position(|t| t.status != ImportStatus::Running)
            {
                self.tasks.remove(i);
            }
        }
        cx.emit(ImportEvent::Finished { id });
        cx.notify();
    }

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
                            TaskManager::global(cx).update(cx, |m, cx| {
                                for x in
                                    t.tasks.iter().filter(|x| x.status == ImportStatus::Running)
                                {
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

/// Open the file (on this background task's thread: it may sample the file) and load it.
async fn run_import(
    session: &SessionHandle,
    job: ImportJob,
    control: &Control,
) -> Result<ImportSummary, TransferError> {
    let source = open(&job.path, &job.read)?;
    let loader = session
        .load(job.spec)
        .await
        .map_err(TransferError::Source)?;
    import_stream(source, loader, job.columns, job.policy, control).await
}

/// The reason an import stopped, for the notification.
fn describe_failure(e: &TransferError) -> String {
    match e {
        TransferError::Source(e) => format!(
            "The database refused the load: {e}. Nothing was loaded (or only what was committed before)."
        ),
        TransferError::Row(r) => format!(
            "{r}. The import stopped and nothing was loaded; choose \"Skip bad rows\" to load the rest."
        ),
        TransferError::TooManyErrors { .. } => {
            format!("{e}. The import stopped and nothing was loaded.")
        }
        other => other.to_string(),
    }
}

/// The summary line for a finished import.
pub fn summary_text(t: &ImportTask, s: &ImportSummary) -> String {
    let mut text = format!(
        "{} rows loaded into {} in {} ({}/s)",
        saveslot_core::group_digits(s.loaded as i64),
        t.job.title,
        crate::export::human_duration(s.elapsed),
        saveslot_core::group_digits(s.rate() as i64),
    );
    if s.rejected > 0 {
        text.push_str(&format!(
            "; {} rows rejected",
            saveslot_core::group_digits(s.rejected as i64)
        ));
        if let Some(first) = s.errors.first() {
            text.push_str(&format!(", the first: {first}"));
        }
        if let ErrorPolicy::WriteRejects { path } = &t.job.policy {
            text.push_str(&format!(" (written to {})", path.display()));
        }
    }
    text
}
