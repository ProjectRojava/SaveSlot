//! Import and copy tasks (Phases 13e, 13f): each runs on sessions of its own, like an export, so
//! the table being loaded never blocks browsing. An import reads a file on a thread; a copy
//! streams a query on a session to the source while another session loads (ADR-049). Progress
//! goes to the task board a few times a second, and the summary (rows loaded and rejected, time,
//! rate) is announced when it ends.

use crate::i18n::t;
use saveslot_core::timing::ActionTag;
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
use saveslot_transfer::copy::copy_stream;
use saveslot_transfer::import::{ColumnMap, ImportSummary, import_stream};
use saveslot_transfer::read::{ReadOptions, open};
use saveslot_transfer::{BATCH_ROWS, Control, ErrorPolicy, TransferError};

use crate::state::AppState;
use crate::task_manager::{NewTask, TaskManager};

const TICK: Duration = Duration::from_millis(150);

/// Everything an import or a copy needs once its dialog is done.
#[derive(Debug, Clone)]
pub struct ImportJob {
    /// The table(s), for lists and notifications ("public.orders").
    pub title: String,
    /// The database it loads into (refreshed in the tree when the job ends).
    pub database: String,
    pub source: JobSource,
    pub policy: ErrorPolicy,
}

/// Where the rows come from.
#[derive(Debug, Clone)]
pub enum JobSource {
    File {
        path: PathBuf,
        read: ReadOptions,
        spec: LoadSpec,
        columns: Vec<ColumnMap>,
    },
    /// Another connection (or this one): each step streams a query into a table.
    Copy {
        /// Boxed: a profile is large, and files are the common case.
        profile: Box<ConnectionProfile>,
        password: Option<Secret>,
        /// Where the rows come from, for the task list ("from production").
        label: String,
        steps: Vec<CopyStep>,
        /// Added on the target once every step is in; a failure is reported, not fatal.
        foreign_keys: Vec<String>,
    },
}

/// One table of a copy.
#[derive(Debug, Clone)]
pub struct CopyStep {
    /// The source query; its columns are the target's, in order.
    pub sql: String,
    pub spec: LoadSpec,
    /// Copy the structure only: the table is created and no rows are read.
    pub structure_only: bool,
}

impl JobSource {
    fn detail(&self) -> String {
        match self {
            JobSource::File { path, .. } => format!("from {}", path.display()),
            JobSource::Copy { label, .. } => format!("from {label}"),
        }
    }

    fn kind(&self) -> TaskKind {
        match self {
            JobSource::File { .. } => TaskKind::Import,
            JobSource::Copy { .. } => TaskKind::Copy,
        }
    }
}

/// What a finished job did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobOutcome {
    pub summary: ImportSummary,
    /// Things that went wrong without failing the job (a foreign key that could not be added).
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportStatus {
    Running,
    Done(JobOutcome),
    Failed(String),
    Cancelled,
}

pub struct ImportTask {
    pub id: u64,
    pub job: ImportJob,
    pub status: ImportStatus,
    pub rows: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    /// The sessions it runs on (target, and the source of a copy), for cancel.
    sessions: Vec<SessionHandle>,
    _task: Option<Task<()>>,
}

impl ImportTask {
    pub fn rows(&self) -> u64 {
        self.rows.load(Ordering::Relaxed)
    }

    /// "Import" or "Copy", for notifications.
    pub fn noun(&self) -> &'static str {
        match self.job.source {
            JobSource::File { .. } => "Import",
            JobSource::Copy { .. } => "Copy",
        }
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
                    kind: job.source.kind(),
                    title: job.title.clone(),
                    detail: job.source.detail(),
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
            let session = match crate::op_log::connect_in(
                &runtime,
                &profile,
                password,
                &ActionTag::new(t!("action-import")),
            )
            .await
            {
                Ok(s) => s,
                Err(e) => {
                    this.update(cx, |t, cx| {
                        t.finish(id, ImportStatus::Failed(e.to_string()), cx)
                    })
                    .ok();
                    return;
                }
            };
            let source = match &j.source {
                JobSource::Copy {
                    profile, password, ..
                } => match crate::op_log::connect_in(
                    &runtime,
                    profile,
                    password.clone(),
                    &ActionTag::new(t!("action-import")),
                )
                .await
                {
                    Ok(s) => Some(s),
                    Err(e) => {
                        session.close();
                        this.update(cx, |t, cx| {
                            let m = format!("The source could not be reached: {e}");
                            t.finish(id, ImportStatus::Failed(m), cx)
                        })
                        .ok();
                        return;
                    }
                },
                JobSource::File { .. } => None,
            };
            this.update(cx, |t, _| {
                if let Some(x) = t.tasks.iter_mut().find(|x| x.id == id) {
                    x.sessions = std::iter::once(session.clone())
                        .chain(source.clone())
                        .collect();
                }
            })
            .ok();
            let (s2, src2) = (session.clone(), source.clone());
            let result = cx
                .background_spawn(async move { run_job(&s2, src2.as_ref(), j, &control).await })
                .await;
            session.close();
            if let Some(s) = source {
                s.close();
            }
            let status = match result {
                Ok(outcome) => ImportStatus::Done(outcome),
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
            sessions: Vec::new(),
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
        for s in t.sessions.clone() {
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
            t.sessions.clear();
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

/// Run the job on `target` (and `source`, for a copy). A file is opened on this background
/// task's thread: it may sample the file.
async fn run_job(
    target: &SessionHandle,
    source: Option<&SessionHandle>,
    job: ImportJob,
    control: &Control,
) -> Result<JobOutcome, TransferError> {
    match job.source {
        JobSource::File {
            path,
            read,
            spec,
            columns,
        } => {
            let file = open(&path, &read)?;
            let loader = target.load(spec).await.map_err(TransferError::Source)?;
            let summary = import_stream(file, loader, columns, job.policy, control).await?;
            Ok(JobOutcome {
                summary,
                notes: vec![],
            })
        }
        JobSource::Copy {
            steps,
            foreign_keys,
            ..
        } => {
            let source = source.ok_or(TransferError::Cancelled)?;
            run_copy(target, source, steps, foreign_keys, job.policy, control).await
        }
    }
}

/// Each step in turn, every table in its own transaction; then the foreign keys, which may point
/// at a table copied by a later step.
async fn run_copy(
    target: &SessionHandle,
    source: &SessionHandle,
    steps: Vec<CopyStep>,
    foreign_keys: Vec<String>,
    policy: ErrorPolicy,
    control: &Control,
) -> Result<JobOutcome, TransferError> {
    let started = std::time::Instant::now();
    let mut summary = ImportSummary {
        loaded: 0,
        rejected: 0,
        errors: vec![],
        elapsed: Duration::ZERO,
    };
    for step in steps {
        if control.cancelled() {
            return Err(TransferError::Cancelled);
        }
        let width = step.spec.target.columns.len();
        let loader = target
            .load(step.spec)
            .await
            .map_err(TransferError::Source)?;
        if step.structure_only {
            loader.finish().await.map_err(TransferError::Source)?;
            continue;
        }
        let mut stream = source
            .stream(&step.sql, vec![], BATCH_ROWS, false)
            .await
            .map_err(TransferError::Source)?;
        let s = copy_stream(&mut stream, loader, width, policy.clone(), control).await?;
        summary.loaded += s.loaded;
        summary.rejected += s.rejected;
        summary.errors.extend(s.errors);
    }
    let mut notes = Vec::new();
    for sql in foreign_keys {
        let r = target
            .execute(&sql, saveslot_core::ExecOptions::default())
            .await
            .map_err(TransferError::Source)?;
        if let saveslot_core::StatementOutcome::Error(e) = r.outcome {
            notes.push(format!("A foreign key could not be added: {e}"));
        }
    }
    summary.elapsed = started.elapsed();
    Ok(JobOutcome { summary, notes })
}

/// The reason an import stopped, for the notification.
fn describe_failure(e: &TransferError) -> String {
    match e {
        TransferError::Source(e) => format!(
            "The database refused the load: {e}. Nothing was loaded (or only what was committed before)."
        ),
        TransferError::Row(r) => format!(
            "{r}. It stopped and nothing was loaded; choose to skip bad rows to load the rest."
        ),
        TransferError::TooManyErrors { .. } => {
            format!("{e}. It stopped and nothing was loaded.")
        }
        other => other.to_string(),
    }
}

/// The summary line for a finished import or copy.
pub fn summary_text(t: &ImportTask, outcome: &JobOutcome) -> String {
    let s = &outcome.summary;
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
    for n in &outcome.notes {
        text.push_str(&format!(". {n}"));
    }
    text
}
