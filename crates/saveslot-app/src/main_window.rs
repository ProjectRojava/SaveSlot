//! Main window: sidebar (schema tree) + tab strip + tab content + status bar.

use gpui_kit::assets::IconName;
use gpui_kit::component::Selectable as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{
    Disableable as _, Icon, IndexPath, ResizablePanelEvent, ResizableState, Sizable as _,
    WindowExt as _, h_flex, h_resizable, resizable_panel, v_flex,
};
use saveslot_core::bookmarks::{BookmarkTarget, ObjectRefKey};
use saveslot_core::timing::ActionTag;
use std::collections::HashMap;
use std::time::Duration;

use gpui_kit::component::StyledExt as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext as _, Context, DispatchPhase, Div, Entity, EventEmitter,
    FocusHandle, Focusable, InteractiveElement as _, IntoElement, Modifiers, MouseButton,
    MouseDownEvent, ParentElement as _, Render, ScrollEvent, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, WeakEntity, Window, canvas,
    div, px,
};
use saveslot_core::{History, RelationRef, TxStatus};
use saveslot_model::{ObjectId, relation_kind_of};
use saveslot_pg::record::RecordRequest;
use saveslot_store::DraftStore;

use crate::actions::*;
use crate::admin_tab::{AdminEvent, AdminTab};
use crate::bookmarks_panel::{self, BookmarksEvent, BookmarksView};
use crate::ddl_problems_tab::{DdlProblemsTab, ProblemsEvent};
use crate::deps_tab::DepsTab;
use crate::diagram_tab::{DiagramEvent, DiagramTab};
use crate::export::{ExportEvent, ExportStatus, ExportTasks, human_bytes};
use crate::files_panel::{FilesEvent, FilesPanel};
use crate::generate_tab::{GenerateTab, GenerateTabEvent};
use crate::history_view::{self, HistoryEvent, HistoryView};
use crate::i18n::t;
use crate::import::{ImportEvent, ImportStatus, ImportTasks};
use crate::jobs_tab::JobsTab;
use crate::keymap::{CTX_MAIN_WINDOW, context_of};
use crate::notify::{Notice, Severity, notify};
use crate::object_dialog::ObjectTarget;
use crate::palette::{
    PaletteEvent, PaletteTab, SearchPalette, Target, ToRun, close_palette, open_palette,
};
use crate::profile_connections::{
    DatabaseChoice, Gone, ProfileConnections, ProfileEvent, report_file,
};
use crate::query_tab::FileState;
use crate::query_tab::RunScope;
use crate::query_tab::{QueryEvent, QueryTab};
use crate::record_dialog::{self, Filled, RecordEvent, RecordStart};
use crate::recording_tab::{Origin, RecordingEvent, RecordingTab};
use crate::routine_tab::{RoutineTab, RoutineTabEvent, RoutineTarget};
use crate::run_config_dialog::Start;
use crate::run_configs::{self, RunConfigs};
use crate::schema_compare_tab::{SchemaCompareEvent, SchemaCompareTab};
use crate::settings_view::open_settings_for;
use crate::sidebar::{ObjectRef, SchemaSidebar, SidebarEvent};
use crate::source_tab::line_start;
use crate::source_tab::{SourceTab, SourceTabEvent, fetch_source};
use crate::state::AppState;
use crate::tabs::{SubView, TableTab, TableTabEvent};
use crate::task_manager::TaskManager;
use crate::theme::{env_color, env_label, is_dark};
use crate::ui;
#[cfg(test)]
use crate::virtual_dialog::VirtualDialog;
use gpui_kit::component::notification::Notification;
use saveslot_model::ObjectKind;
use std::path::PathBuf;

mod external_tool;
pub(crate) mod run_config;
mod status_bar;

pub use run_config::After;

pub enum MainWindowEvent {
    /// The user disconnected; return to the connection manager.
    Closed,
    /// Disconnected to connect to `profile` and show `after` there.
    SwitchTo { profile: uuid::Uuid, after: After },
}

impl EventEmitter<MainWindowEvent> for MainWindow {}

pub enum TabView {
    Table(Box<RelationRef>, Entity<TableTab>),
    Query(Entity<QueryTab>),
    Source(Entity<SourceTab>),
    Deps(Entity<DepsTab>),
    Jobs(Entity<JobsTab>),
    Admin(Entity<AdminTab>),
    Template(Entity<crate::template_tab::TemplateTab>),
    Routine(Entity<RoutineTab>),
    Generate(Entity<GenerateTab>),
    Compare(Entity<SchemaCompareTab>),
    Diagram(Entity<DiagramTab>),
    Problems(Entity<DdlProblemsTab>),
    Recording(Entity<RecordingTab>),
}

/// A tab as the Services window sees it.
#[derive(Clone)]
pub struct TabInfo {
    pub id: u64,
    pub title: String,
    pub is_console: bool,
    pub active: bool,
}

pub struct MainTab {
    pub id: u64,
    pub title: String,
    pub view: TabView,
    pub dirty: bool,
    /// Console tabs only: the key of the draft saved for it (see `DraftStore`).
    pub draft_slot: Option<i64>,
}

impl MainTab {
    pub fn object(&self) -> Option<&RelationRef> {
        match &self.view {
            TabView::Table(o, _) => Some(o),
            TabView::Query(_)
            | TabView::Source(_)
            | TabView::Deps(_)
            | TabView::Jobs(_)
            | TabView::Admin(_)
            | TabView::Template(_)
            | TabView::Routine(_)
            | TabView::Generate(_)
            | TabView::Compare(_)
            | TabView::Diagram(_)
            | TabView::Problems(_)
            | TabView::Recording(_) => None,
        }
    }

    pub fn table_view(&self) -> Option<&Entity<TableTab>> {
        match &self.view {
            TabView::Table(_, v) => Some(v),
            TabView::Query(_)
            | TabView::Source(_)
            | TabView::Deps(_)
            | TabView::Jobs(_)
            | TabView::Admin(_)
            | TabView::Template(_)
            | TabView::Routine(_)
            | TabView::Generate(_)
            | TabView::Compare(_)
            | TabView::Diagram(_)
            | TabView::Problems(_)
            | TabView::Recording(_) => None,
        }
    }

    pub fn query_view(&self) -> Option<&Entity<QueryTab>> {
        match &self.view {
            TabView::Query(v) => Some(v),
            TabView::Table(..)
            | TabView::Source(_)
            | TabView::Deps(_)
            | TabView::Jobs(_)
            | TabView::Admin(_)
            | TabView::Template(_)
            | TabView::Routine(_)
            | TabView::Generate(_)
            | TabView::Compare(_)
            | TabView::Diagram(_)
            | TabView::Problems(_)
            | TabView::Recording(_) => None,
        }
    }
}

/// Where to put the caret in a tab's text.
#[derive(Clone, Copy)]
enum Caret {
    /// A byte offset.
    Offset(usize),
    /// The start of a line, from 1.
    Line(u64),
}

pub struct MainWindow {
    pub conns: Entity<ProfileConnections>,
    pub sidebar: Entity<SchemaSidebar>,
    pub files: Entity<FilesPanel>,
    pub run_configs: Entity<RunConfigs>,
    /// The script of a run configuration is being read, to be run.
    opening_configuration: bool,
    /// The left side shows the Files window instead of the database explorer.
    show_files: bool,
    pub tabs: Vec<MainTab>,
    pub active: Option<usize>,
    next_tab_id: u64,
    /// The last virtual keys dialog opened.
    #[cfg(test)]
    virtual_dialog: Option<Entity<VirtualDialog>>,
    query_counter: usize,
    /// Database switcher: expands + scrolls to the database in the tree.
    db_select: Entity<SelectState<Vec<DatabaseChoice>>>,
    db_names: Vec<DatabaseChoice>,
    panel_state: Entity<ResizableState>,
    focus: FocusHandle,
    drafts: DraftStore,
    /// Hash of the text last written for each draft slot (unchanged consoles are not rewritten).
    saved_drafts: HashMap<i64, u64>,
    /// Hash of the unsaved text last kept for each open file.
    saved_recovery: HashMap<PathBuf, u64>,
    /// Why the last [`Self::save_drafts`] could not keep some text.
    unkept: Option<String>,
    next_draft_slot: i64,
    draft_task: Option<Task<()>>,
    /// How many consoles the last start restored (shown once).
    pub restored_consoles: usize,
    /// The window title last set (avoids touching the platform every frame).
    last_title: String,
    /// Tabs in the order they were visited (Back / Forward).
    nav: History<u64>,
    /// Objects chosen in the palette or opened from the explorer, newest first.
    recent: Vec<ObjectId>,
    /// The last data search, kept so its results are still there after opening a hit.
    data_search: Option<Entity<crate::data_search_view::DataSearchView>>,
    /// The mouse was used while only Shift was down, so letting go of it is not a press of Shift.
    shift_click: bool,
    /// Waits for the start of a recording, while its dialog is open.
    record_started: Option<Subscription>,
    #[cfg(test)]
    pub record_dialog: Option<gpui_kit::WeakEntity<record_dialog::RecordDialog>>,
    _subs: Vec<Subscription>,
}

impl MainWindow {
    pub fn new(
        conns: Entity<ProfileConnections>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let primary = conns.read(cx).primary_database();
        let choice = conns.read(cx).database_choice(&primary);
        let db_select = cx
            .new(|cx| SelectState::new(vec![choice.clone()], Some(IndexPath::new(0)), window, cx));
        let sidebar = cx.new(|cx| SchemaSidebar::new(conns.clone(), window, cx));
        let files = cx.new(FilesPanel::new);
        let run_configs = cx.new(RunConfigs::new);
        let panel_state = cx.new(|_| ResizableState::default());

        let mut subs = Vec::new();
        subs.push(cx.observe_in(&conns, window, |this, _, window, cx| {
            this.sync_database_list(window, cx);
            cx.notify();
        }));
        subs.push(cx.subscribe(&conns, |this, _, ev: &ProfileEvent, cx| {
            if let ProfileEvent::Dropped { database, objects } = ev {
                this.close_dropped(database, objects, cx);
            }
        }));
        subs.push(
            cx.subscribe_in(&conns, window, |this, _, ev: &ProfileEvent, window, cx| {
                if let ProfileEvent::OpenSql { database, sql } = ev {
                    this.new_query_tab(database.clone(), Some(sql.clone()), window, cx);
                }
            }),
        );
        subs.push(cx.subscribe_in(&files, window, Self::on_files_event));
        subs.push(cx.subscribe_in(
            &sidebar,
            window,
            |this, _, ev: &SidebarEvent, window, cx| match ev {
                ev if ev.needs_server() && this.refuse_without_server(cx) => {}
                SidebarEvent::OpenPlace { object, part } => {
                    this.open_place(Some(&object.id), &object.name, part.as_deref(), window, cx);
                }
                SidebarEvent::Open { target, sub } => {
                    this.open_relation(target.clone(), *sub, window, cx)
                }
                SidebarEvent::SelectStar(t) => {
                    let d = this.conns.read(cx).session.info().dialect();
                    let sql = t.select_star_sql(d, 100);
                    this.new_query_tab(t.database.clone(), Some(sql), window, cx);
                }
                SidebarEvent::Export(t) => {
                    let name = format!("{}.{}", t.schema, t.name);
                    let d = this.conns.read(cx).session.info().dialect();
                    let req = crate::export_dialog::request_for(
                        &this.conns,
                        &t.database,
                        name.clone(),
                        format!("{} {name}, all rows", relation_noun(t)),
                        t.export_all_sql(d),
                        cx,
                    )
                    .with_relation(t.clone());
                    crate::export_dialog::open_export_dialog(req, window, cx);
                }
                SidebarEvent::ExportTables {
                    database,
                    schema,
                    tables,
                } => {
                    let req = crate::export_dialog::request_for_tables(
                        &this.conns,
                        database,
                        schema,
                        tables.clone(),
                        cx,
                    );
                    crate::export_dialog::open_export_dialog(req, window, cx);
                }
                SidebarEvent::Copy {
                    database,
                    source,
                    target,
                } => {
                    let req = crate::copy_dialog::request_for(
                        &this.conns,
                        database,
                        source.clone(),
                        target.clone(),
                        cx,
                    );
                    crate::copy_dialog::open_copy_dialog(req, window, cx);
                }
                SidebarEvent::GenerateTestData(table) => {
                    let req = crate::test_data_dialog::request_for(&this.conns, table.clone(), cx);
                    crate::test_data_dialog::open_test_data_dialog(req, window, cx);
                }
                SidebarEvent::Maintenance(table) => {
                    if this.conns.read(cx).session.info().capabilities.contains(saveslot_core::Capabilities::MAINTENANCE) {
                        let d = crate::maintenance_dialog::open_maintenance_dialog(
                            this.conns.clone(),
                            table.clone(),
                            window,
                            cx,
                        );
                        this._subs.push(cx.subscribe_in(
                            &d,
                            window,
                            |this, _, ev: &crate::maintenance_dialog::MaintenanceEvent, window, cx| {
                                let crate::maintenance_dialog::MaintenanceEvent::OpenInConsole { database, sql } = ev;
                                this.open_console(database.clone(), Some(sql.clone()), None, None, window, cx);
                            },
                        ));
                    }
                }
                SidebarEvent::ClusterJob(table) => {
                    if this.conns.read(cx).session.info().capabilities.contains(saveslot_core::Capabilities::BACKUP_RESTORE) {
                        let d = crate::cockroach_job_dialog::open_job_dialog(this.conns.clone(), table.clone(), window, cx);
                        this._subs.push(cx.subscribe_in(
                            &d,
                            window,
                            |this, _, ev: &crate::cockroach_job_dialog::JobDialogEvent, window, cx| match ev {
                                crate::cockroach_job_dialog::JobDialogEvent::OpenInConsole { database, sql } => {
                                    this.open_console(database.clone(), Some(sql.clone()), None, None, window, cx);
                                }
                                crate::cockroach_job_dialog::JobDialogEvent::Started { database } => {
                                    this.open_jobs(database.clone(), cx);
                                }
                            },
                        ));
                    }
                }
                SidebarEvent::Bookmark(o) => this.bookmark_object(o, cx),
                SidebarEvent::FindUsages { database, schema, target, label } => {
                    this.open_usages(
                        database.clone(),
                        schema.clone(),
                        target.clone(),
                        label.clone(),
                        window,
                        cx,
                    );
                }
                SidebarEvent::EditGrants { database, schema, name } => {
                    let d = crate::grants_dialog::open_grants_dialog(
                        this.conns.clone(),
                        crate::grants_dialog::GrantsTarget { database: database.clone(), schema: schema.clone(), name: name.clone() },
                        window,
                        cx,
                    );
                    this._subs.push(cx.subscribe_in(&d, window, |this, _, ev: &crate::grants_dialog::GrantsEvent, window, cx| {
                        let crate::grants_dialog::GrantsEvent::OpenInConsole { database, sql } = ev;
                        this.open_console(database.clone(), Some(sql.clone()), None, None, window, cx);
                    }));
                }
                SidebarEvent::SearchData { database, schema } => {
                    this.open_data_search(database, schema.clone(), window, cx);
                }
                SidebarEvent::RunScript { database } => {
                    let req = crate::script_dialog::request_for(&this.conns, database, cx);
                    crate::script_dialog::open_script_dialog(req, window, cx);
                }
                SidebarEvent::Dump {
                    database,
                    schema,
                    restore,
                } => {
                    let req = crate::dump_dialog::request_for(
                        &this.conns,
                        database,
                        schema.clone(),
                        *restore,
                        cx,
                    );
                    crate::dump_dialog::open_dump_dialog(req, window, cx);
                }
                SidebarEvent::Import {
                    database,
                    schema,
                    table,
                } => {
                    let req = crate::import_dialog::request_for(
                        &this.conns,
                        database,
                        schema,
                        table.clone(),
                        cx,
                    );
                    crate::import_dialog::open_import_dialog(req, window, cx);
                }
                SidebarEvent::ShowDiagram {
                    database,
                    schema,
                    table,
                } => this.open_diagram(database.clone(), schema.clone(), table.clone(), window, cx),
                SidebarEvent::CompareSchema { database, schema } => {
                    this.open_compare(database.clone(), schema.clone(), window, cx)
                }
                SidebarEvent::VirtualKeys(o) => this.open_virtual_keys(o.clone(), window, cx),
                SidebarEvent::SaveSnapshot { database, schema } => {
                    this.save_snapshot(database.clone(), schema.clone(), window, cx)
                }
                SidebarEvent::GenerateSql {
                    database,
                    schema,
                    only,
                } => {
                    this.open_generator(database.clone(), schema.clone(), only.clone(), window, cx)
                }
                SidebarEvent::Dialog(target) => this.object_dialog(target.clone(), window, cx),
                SidebarEvent::EditRoutine(o) => {
                    this.remember_object(&o.id);
                    this.open_routine(RoutineTarget::Existing(o.clone()), window, cx)
                }
                SidebarEvent::NewRoutine {
                    database,
                    schema,
                    kind,
                    table,
                } => this.new_routine(database, schema, *kind, table.as_deref(), window, cx),
                SidebarEvent::ShowSource(o) => {
                    this.remember_object(&o.id);
                    this.open_source(o.clone(), window, cx)
                }
                SidebarEvent::CopyDdl(o) => this.copy_ddl(o.clone(), window, cx),
                SidebarEvent::ShowDependencies(o) => this.open_dependencies(o.clone(), cx),
                SidebarEvent::EditComment {
                    object,
                    column,
                    current,
                } => crate::comment_dialog::open_comment_dialog(
                    this.conns.clone(),
                    object.clone(),
                    column.clone(),
                    current.clone(),
                    window,
                    cx,
                ),
                SidebarEvent::Drop(o) => this.drop_object(o.clone(), window, cx),
                SidebarEvent::Table(target) => this.table_dialog(target.clone(), window, cx),
                SidebarEvent::ModifyTable(r) => this.modify_table(r.clone(), window, cx),
                SidebarEvent::OpenJobs { database } => this.open_jobs(database.clone(), cx),
                SidebarEvent::OpenAdmin { database, view } => {
                    this.open_admin(database.clone(), *view, window, cx)
                }
            },
        ));
        let tasks = ExportTasks::global(cx);
        subs.push(
            cx.subscribe_in(&tasks, window, |_, tasks, ev: &ExportEvent, window, cx| {
                let ExportEvent::Finished { id } = ev;
                let Some(t) = tasks.read(cx).get(*id) else {
                    return;
                };
                let notice = match &t.status {
                    ExportStatus::Done => Notice::new(
                        Severity::Success,
                        "Export finished",
                        match t.job.path() {
                            Some(p) => format!(
                                "{} rows, {} written to {}",
                                saveslot_core::group_digits(t.rows() as i64),
                                human_bytes(t.bytes()),
                                p.display()
                            ),
                            None => format!(
                                "{} rows, {} copied to the clipboard",
                                saveslot_core::group_digits(t.rows() as i64),
                                human_bytes(t.bytes()),
                            ),
                        },
                    ),
                    ExportStatus::Cancelled => Notice::new(
                        Severity::Info,
                        "Export cancelled",
                        "The partial file was removed.",
                    ),
                    ExportStatus::Failed(m) => {
                        Notice::new(Severity::Error, "Export failed", m.clone())
                    }
                    ExportStatus::Queued | ExportStatus::Running => return,
                };
                notify(window, cx, notice);
            }),
        );
        subs.push(cx.observe(&tasks, |_, _, cx| cx.notify()));
        let imports = ImportTasks::global(cx);
        subs.push(cx.subscribe_in(
            &imports,
            window,
            |this, imports, ev: &ImportEvent, window, cx| {
                let ImportEvent::Finished { id } = ev;
                let Some(t) = imports.read(cx).get(*id) else {
                    return;
                };
                let notice = match &t.status {
                    ImportStatus::Done(o) => Notice::new(
                        if o.summary.rejected > 0 || !o.notes.is_empty() {
                            Severity::Warning
                        } else {
                            Severity::Success
                        },
                        format!("{} finished", t.noun()),
                        crate::import::summary_text(t, o),
                    ),
                    ImportStatus::Cancelled => Notice::new(
                        Severity::Info,
                        format!("{} cancelled", t.noun()),
                        "The load was rolled back; rows committed by \"commit every\" stay.",
                    ),
                    ImportStatus::Failed(m) => {
                        Notice::new(Severity::Error, format!("{} failed", t.noun()), m.clone())
                    }
                    ImportStatus::Running => return,
                };
                // A new table (or new rows) shows in the tree and its counts.
                let db = t.job.database.clone();
                this.sidebar.update(cx, |s, cx| s.refresh_database(&db, cx));
                notify(window, cx, notice);
            },
        ));
        let runs = crate::dump_dialog::ToolRuns::global(cx);
        subs.push(cx.subscribe_in(
            &runs,
            window,
            |this, _, ev: &crate::dump_dialog::ToolRunEvent, window, cx| {
                let crate::dump_dialog::ToolRunEvent::Finished {
                    kind,
                    database,
                    outcome,
                } = ev;
                let notice = match outcome {
                    Ok(m) => Notice::new(
                        Severity::Success,
                        format!("{} finished", kind.label()),
                        m.clone(),
                    ),
                    Err(m) if m == "Cancelled." => Notice::new(
                        Severity::Info,
                        format!("{} cancelled", kind.label()),
                        "It was stopped; the log is in Background tasks.",
                    ),
                    Err(m) => Notice::new(
                        Severity::Error,
                        format!("{} failed", kind.label()),
                        format!("{m} The full log is in Background tasks."),
                    ),
                };
                if matches!(
                    kind,
                    saveslot_core::tasks::TaskKind::Restore
                        | saveslot_core::tasks::TaskKind::Script
                ) {
                    this.sidebar
                        .update(cx, |s, cx| s.refresh_database(database, cx));
                }
                notify(window, cx, notice);
            },
        ));
        let manager = TaskManager::global(cx);
        subs.push(cx.observe(&manager, |_, _, cx| cx.notify()));
        subs.push(cx.subscribe_in(
            &db_select,
            window,
            |this, _, ev: &SelectEvent<Vec<DatabaseChoice>>, _, cx| {
                let SelectEvent::Confirm(Some(db)) = ev else {
                    return;
                };
                let db = db.clone();
                this.sidebar.update(cx, |s, cx| s.reveal_database(&db, cx));
            },
        ));
        subs.push(
            cx.subscribe(&panel_state, |this, state, _: &ResizablePanelEvent, cx| {
                if let Some(w) = state.read(cx).sizes().first() {
                    let w: f32 = (*w).into();
                    this.remember_sidebar_width(w, cx);
                }
            }),
        );
        let focus = cx.focus_handle();
        let sidebar_focus = sidebar.read(cx).focus_handle(cx);
        window.focus(&sidebar_focus, cx);
        let mut this = Self {
            conns,
            sidebar,
            files,
            run_configs,
            opening_configuration: false,
            show_files: false,
            tabs: Vec::new(),
            active: None,
            next_tab_id: 1,
            #[cfg(test)]
            virtual_dialog: None,
            data_search: None,
            query_counter: 0,
            db_select,
            db_names: vec![choice],
            panel_state,
            focus,
            drafts: DraftStore::new(cx.global::<AppState>().db.clone()),
            saved_drafts: HashMap::new(),
            saved_recovery: HashMap::new(),
            unkept: None,
            next_draft_slot: 1,
            draft_task: None,
            restored_consoles: 0,
            last_title: String::new(),
            nav: History::default(),
            recent: Vec::new(),
            shift_click: false,
            record_started: None,
            #[cfg(test)]
            record_dialog: None,
            _subs: subs,
        };
        this.watch_shift_clicks(window, cx);
        this.sync_database_list(window, cx);
        this.restore_consoles(window, cx);
        this.restore_files(window, cx);
        this.start_draft_saver(window, cx);
        this.prune_history(cx);
        this.say_watch_fallback(window, cx);
        // Git run elsewhere (a commit, a checkout) shows when the window is used again.
        this._subs
            .push(cx.observe_window_activation(window, |_, window, cx| {
                if window.is_window_active()
                    && let Some(workspace) = crate::workspace_state::current(cx)
                {
                    workspace.update(cx, |w, cx| w.refresh_git(cx));
                }
            }));
        if let Some(workspace) = crate::workspace_state::current(cx) {
            this._subs
                .push(cx.observe_in(&workspace, window, |this, _, window, cx| {
                    this.say_watch_fallback(window, cx)
                }));
        }
        this
    }

    /// Say once that changed files are found by looking now and then, and why.
    fn say_watch_fallback(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(workspace) = crate::workspace_state::current(cx) else {
            return;
        };
        if let Some(why) = workspace.update(cx, |w, _| w.watch_fallback.take()) {
            notify(
                window,
                cx,
                Notice::new(Severity::Warning, t!("workspace-polling"), why),
            );
        }
    }

    /// Show tab `ix` and remember it for Back / Forward.
    #[cfg(test)]
    pub fn files_shown(&self) -> bool {
        self.show_files
    }

    pub fn show_side(&mut self, files: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.show_files = files;
        let focus = if files {
            self.files.focus_handle(cx)
        } else {
            self.sidebar.focus_handle(cx)
        };
        window.focus(&focus, cx);
        cx.notify();
    }

    fn on_files_event(
        &mut self,
        _: &Entity<FilesPanel>,
        ev: &FilesEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            FilesEvent::History(path) => {
                self.show_history(history_view::file_key(path), window, cx);
            }
            FilesEvent::Delete(path) => self.confirm_delete_file(path.clone(), window, cx),
            FilesEvent::Open(path) => self.open_file(path.clone(), window, cx),
            FilesEvent::Moved { from, to } => {
                self.files_moved(from, to, cx);
                self.move_mappings(from, to, window, cx);
                self.move_run_configs(from, to, window, cx);
            }
            FilesEvent::Removed(path) => self.files_removed(path, cx),
        }
    }

    fn confirm_delete_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let files = self.files.clone();
        let mut body = if self.unsaved_under(&path, cx) {
            t!("files-delete-unsaved")
        } else {
            t!("files-delete-body")
        };
        let used = self.run_configs.update(cx, |all, cx| {
            all.refresh(cx);
            all.using(&path)
        });
        if let Some(broken) = run_config::will_break(&used) {
            body = format!("{body} {broken}");
        }
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (files, path) = (files.clone(), path.clone());
            alert
                .title(t!("files-delete-title", name = name.clone()))
                .description(body.clone())
                .ok_text(t!("files-delete"))
                .ok_variant(ButtonVariant::Danger)
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    if let Err(why) = files.update(cx, |f, cx| f.delete(&path, cx)) {
                        notify(
                            window,
                            cx,
                            Notice::new(Severity::Warning, t!("files-failed"), why),
                        );
                    }
                    true
                })
        });
    }

    // ---- bookmarks ---------------------------------------------------------------------------

    fn bookmark_object(&mut self, o: &ObjectRef, cx: &mut Context<Self>) {
        let target = BookmarkTarget::Object(ObjectRefKey {
            database: o.database.clone(),
            schema: o.schema.clone(),
            name: o.name.clone(),
            kind: o.kind.label().to_owned(),
        });
        let called = format!("{}.{}", o.schema, o.name);
        bookmarks_panel::change(cx, |marks| {
            marks.toggle(target, &called);
            true
        });
    }

    /// The history key, text and title of every tab that can hold bookmarks.
    fn bookmarkable_tabs(&self, cx: &App) -> Vec<(String, String, String)> {
        self.tabs
            .iter()
            .filter_map(|t| {
                let q = t.query_view()?.read(cx);
                Some((q.history_key(cx)?, q.draft_text(cx).0, t.title.clone()))
            })
            .collect()
    }

    pub fn show_bookmarks(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<BookmarksView> {
        let open = self.bookmarkable_tabs(cx);
        let view = cx.new(|cx| BookmarksView::new(open, cx));
        self._subs.push(cx.subscribe_in(
            &view,
            window,
            |this, _, ev: &BookmarksEvent, window, cx| {
                let BookmarksEvent::Jump(target) = ev;
                window.close_dialog(cx);
                this.jump_to_bookmark(target, window, cx);
            },
        ));
        let shown = view.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(t!("bookmarks-title"))
                .width(px(720.))
                .child(shown.clone())
        });
        view
    }

    fn jump_to_bookmark(
        &mut self,
        target: &BookmarkTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            BookmarkTarget::Object(key) => {
                let found = self
                    .conns
                    .read(cx)
                    .models
                    .get(&key.database)
                    .and_then(|m| m.model.as_ref())
                    .and_then(|m| m.schemas.iter().find(|s| s.name == key.schema))
                    .and_then(|s| {
                        s.objects
                            .iter()
                            .find(|o| o.meta.name == key.name && o.meta.kind.label() == key.kind)
                    })
                    .map(|o| ObjectRef {
                        database: key.database.clone(),
                        schema: key.schema.clone(),
                        name: key.name.clone(),
                        kind: o.meta.kind,
                        id: o.meta.id.clone(),
                    });
                match found {
                    Some(o) => self.go_to_object(&o, None, window, cx),
                    None => notify(
                        window,
                        cx,
                        Notice::new(
                            Severity::Warning,
                            t!("bookmarks-gone"),
                            format!("{}.{}.{}", key.database, key.schema, key.name),
                        ),
                    ),
                }
            }
            BookmarkTarget::Line { key, line } => {
                let tab = self.tabs.iter().position(|t| {
                    t.query_view()
                        .is_some_and(|q| q.read(cx).history_key(cx).as_ref() == Some(key))
                });
                let text = tab
                    .and_then(|ix| self.tabs[ix].query_view())
                    .map(|q| q.read(cx).draft_text(cx).0);
                if let (Some(ix), Some(text)) = (tab, text) {
                    self.select_tab(ix, cx);
                    let at = Caret::Offset(line_start(&text, *line as usize));
                    self.place_caret(ix, Some(at), window, cx);
                } else if let Some(path) = history_view::key_path(key) {
                    let at = saveslot_store::read_text(&path)
                        .map(|f| line_start(&f.text, *line as usize))
                        .ok();
                    self.open_file_at(path, at, window, cx);
                }
            }
        }
    }

    // ---- usages ------------------------------------------------------------------------------

    /// The consoles and file tabs of `database`, as the usage search reads them.
    fn usage_tabs(&self, database: &str, cx: &App) -> Vec<crate::usages_dialog::ConsoleSource> {
        let root = crate::workspace_state::current(cx).map(|w| w.read(cx).open.root.clone());
        self.tabs
            .iter()
            .filter_map(|t| {
                let view = t.query_view()?;
                let q = view.read(cx);
                // A tab of another database, or of another data source, names other tables.
                if q.database != database || q.mapped_elsewhere(cx).is_some() {
                    return None;
                }
                let path = q.file().map(|f| f.path.clone());
                let title = match (&path, &root) {
                    (Some(path), Some(root)) => path
                        .strip_prefix(root)
                        .map_or_else(|_| t.title.clone(), |p| p.display().to_string()),
                    _ => t.title.clone(),
                };
                Some(crate::usages_dialog::ConsoleSource {
                    tab_id: t.id,
                    title,
                    text: q.text(cx),
                    path,
                    search_path: q.schema.clone().into_iter().collect(),
                    tab: Some(view.downgrade()),
                })
            })
            .collect()
    }

    /// Find usages of `target`, and rename it.
    pub fn open_usages(
        &mut self,
        database: String,
        schema: String,
        target: saveslot_lang::UsageTarget,
        label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<crate::usages_dialog::UsagesDialog> {
        use crate::usages_dialog::{UsagesEvent, UsagesTarget, open_usages_dialog};
        let tabs = self.usage_tabs(&database, cx);
        let dialog = open_usages_dialog(
            self.conns.clone(),
            UsagesTarget {
                database,
                schema,
                target,
                label,
            },
            tabs,
            window,
            cx,
        );
        self._subs.push(cx.subscribe_in(
            &dialog,
            window,
            |this, _, ev: &UsagesEvent, window, cx| match ev {
                UsagesEvent::OpenInConsole { database, sql } => {
                    this.open_console(database.clone(), Some(sql.clone()), None, None, window, cx);
                }
                UsagesEvent::ApplyToConsoles(edits) => {
                    for (id, text) in edits {
                        let tab = this.tabs.iter().find(|t| t.id == *id);
                        if let Some(q) = tab.and_then(MainTab::query_view) {
                            q.update(cx, |q, cx| q.replace_text(text.clone(), window, cx));
                        }
                    }
                }
            },
        ));
        dialog
    }

    // ---- local history ---------------------------------------------------------------------

    /// Show the history of a file, a folder or a console, by its history key.
    pub fn show_history(
        &mut self,
        key: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<HistoryView> {
        let open: HashMap<String, String> = self
            .tabs
            .iter()
            .filter_map(|t| {
                let q = t.query_view()?.read(cx);
                Some((q.history_key(cx)?, q.text_as_stored(cx)))
            })
            .collect();
        let name = history_view::key_path(&key)
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .or_else(|| {
                self.tabs
                    .iter()
                    .find(|t| {
                        t.query_view()
                            .is_some_and(|q| q.read(cx).history_key(cx).as_ref() == Some(&key))
                    })
                    .map(|t| t.title.clone())
            })
            .unwrap_or_default();
        let view = cx.new(|cx| HistoryView::new(key, open, cx));
        self._subs.push(cx.subscribe_in(
            &view,
            window,
            |this, _, ev: &HistoryEvent, window, cx| {
                let HistoryEvent::Restore { key, text } = ev;
                window.close_dialog(cx);
                this.restore_snapshot(key, text, window, cx);
            },
        ));
        history_view::show(t!("history-title", name = name), view.clone(), window, cx);
        view
    }

    fn restore_snapshot(
        &mut self,
        key: &str,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = self.tabs.iter().position(|t| {
            t.query_view()
                .is_some_and(|q| q.read(cx).history_key(cx).as_deref() == Some(key))
        });
        if let Some(ix) = open {
            self.select_tab(ix, cx);
            if let Some(q) = self.tabs[ix].query_view().cloned() {
                q.update(cx, |q, cx| q.restore_text(text, window, cx));
            }
            return;
        }
        match history_view::key_path(key) {
            Some(path) => {
                if history_view::write_back(&path, text, window, cx) {
                    self.files.update(cx, |f, cx| f.reload(cx));
                    self.open_file(path, window, cx);
                }
            }
            // A console that has been closed: its text comes back in a new one.
            None => {
                let database = self.conns.read(cx).primary_database();
                self.new_query_tab(database, Some(text.to_string()), window, cx);
            }
        }
    }

    // ---- files -----------------------------------------------------------------------------

    /// The open file tabs: index, tab and the file's path.
    fn file_tabs(&self, cx: &App) -> Vec<(usize, Entity<QueryTab>, PathBuf)> {
        self.tabs
            .iter()
            .enumerate()
            .filter_map(|(ix, t)| {
                let q = t.query_view()?;
                let path = q.read(cx).file()?.path.clone();
                Some((ix, q.clone(), path))
            })
            .collect()
    }

    /// Open `path` in the editor, or show the tab that has it.
    pub fn open_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.open_file_at(path, None, window, cx);
    }

    /// Open a file and, with `at`, put the caret at that byte offset.
    pub fn open_file_at(
        &mut self,
        path: PathBuf,
        at: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_file_caret(path, at.map(Caret::Offset), window, cx);
    }

    /// Open a file with the caret at the start of `line` (from 1) of the text that is there.
    pub fn open_file_line(
        &mut self,
        path: PathBuf,
        line: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_file_caret(path, Some(Caret::Line(line)), window, cx);
    }

    /// A data source without a server has no tab for an object: show the statement that made it
    /// (or its index `part`) instead. Whether that was so, and the request is handled.
    fn open_place(
        &mut self,
        id: Option<&ObjectId>,
        name: &str,
        part: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let conns = self.conns.read(cx);
        if conns.runs_statements() {
            return false;
        }
        match id.and_then(|id| conns.place_of(id, part)) {
            Some((path, line)) => self.open_file_line(path, line, window, cx),
            None => notify(
                window,
                cx,
                Notice::new(
                    Severity::Info,
                    t!("ddl-folder-nothing-to-open"),
                    t!("ddl-folder-no-place", name = name.to_owned()),
                ),
            ),
        }
        true
    }

    /// The model's id of an open request's table or view.
    fn relation_id(&self, r: &RelationRef, cx: &gpui_kit::App) -> Option<ObjectId> {
        let conns = self.conns.read(cx);
        let model = conns.models.get(&r.database)?.model.as_deref()?;
        let found = model.schema(&r.schema)?.objects.iter().find(|o| {
            o.meta.name == r.name && saveslot_model::relation_kind_of(o.meta.kind) == Some(r.kind)
        })?;
        Some(found.meta.id.clone())
    }

    fn open_file_caret(
        &mut self,
        path: PathBuf,
        at: Option<Caret>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((ix, q, _)) = self.file_tabs(cx).into_iter().find(|(_, _, p)| *p == path) {
            self.select_tab(ix, cx);
            let focus = q.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            q.update(cx, |q, cx| q.check_disk(window, cx));
            self.place_caret(ix, at, window, cx);
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let read = {
                let path = path.clone();
                cx.background_spawn(async move { saveslot_store::read_text(&path) })
                    .await
            };
            this.update_in(cx, |this, window, cx| {
                // Asked for twice, or brought back by the restore, before the read came back.
                if let Some(ix) = this.tab_of_file(&path, cx) {
                    this.select_tab(ix, cx);
                    return this.place_caret(ix, at, window, cx);
                }
                this.open_read_file(path.clone(), read, window, cx);
                if let Some(ix) = this.tab_of_file(&path, cx) {
                    this.place_caret(ix, at, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// A tab for the file `path`, just read, with its unsaved text if some was kept.
    fn open_read_file(
        &mut self,
        path: PathBuf,
        read: Result<saveslot_store::TextFile, saveslot_store::FileError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kept = self
            .drafts
            .recoveries()
            .into_iter()
            .find(|r| r.path == path);
        match (read, kept) {
            (read, Some(kept)) => self.open_recovered(kept, read, window, cx),
            (Ok(disk), None) => {
                let text = disk.text.clone();
                self.open_file_tab(path, text, disk, false, false, window, cx);
            }
            (Err(e), None) => notify(
                window,
                cx,
                Notice::new(
                    Severity::Error,
                    t!("file-not-opened"),
                    format!("{}: {e}", path.display()),
                ),
            ),
        }
    }

    fn place_caret(
        &mut self,
        ix: usize,
        at: Option<Caret>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(at), Some(q)) = (at, self.tabs.get(ix).and_then(MainTab::query_view)) else {
            return;
        };
        let q = q.clone();
        // Once a dialog that asked for this has closed and handed the focus back.
        window.defer(cx, move |window, cx| {
            q.update(cx, |q, cx| {
                // The text may have changed since `at` was found.
                let text = q.draft_text(cx).0;
                let mut at = match at {
                    Caret::Offset(at) => at.min(text.len()),
                    Caret::Line(line) => {
                        line_start(&text, usize::try_from(line).unwrap_or(usize::MAX))
                    }
                };
                while !text.is_char_boundary(at) {
                    at -= 1;
                }
                q.set_caret(at, window, cx);
            });
            let focus = q.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        });
    }

    fn tab_of_file(&self, path: &std::path::Path, cx: &App) -> Option<usize> {
        self.file_tabs(cx)
            .into_iter()
            .find(|(_, _, p)| p == path)
            .map(|(ix, _, _)| ix)
    }

    /// A tab with the unsaved text `kept`, over what the disk holds now.
    fn open_recovered(
        &mut self,
        kept: saveslot_store::Recovery,
        disk: Result<saveslot_store::TextFile, saveslot_store::FileError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let gone = disk.is_err();
        let mut disk = disk.unwrap_or_else(|_| saveslot_store::TextFile {
            text: String::new(),
            stamp: saveslot_store::FileStamp {
                len: 0,
                modified: None,
                hash: kept.base,
            },
            crlf: false,
            bom: false,
        });
        let changed = disk.stamp.hash != kept.base;
        disk.stamp.hash = kept.base;
        self.open_file_tab(kept.path, kept.text, disk, changed, gone, window, cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn open_file_tab(
        &mut self,
        path: PathBuf,
        text: String,
        disk: saveslot_store::TextFile,
        changed: bool,
        gone: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let database = self.conns.read(cx).primary_database();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.open_console(database, Some(text), None, Some(name), window, cx);
        if let Some(q) = self.tabs.last().and_then(|t| t.query_view()) {
            q.update(cx, |q, cx| {
                q.bind_file(path, disk, changed, gone, window, cx)
            });
        }
    }

    /// Bring back the files that had unsaved changes when SaveSlot last ended.
    fn restore_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let kept = self.drafts.recoveries();
        if kept.is_empty() {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let read = cx
                .background_spawn(async move {
                    kept.into_iter()
                        .map(|r| (saveslot_store::read_text(&r.path), r))
                        .collect::<Vec<_>>()
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                for (disk, kept) in read {
                    if this.tab_of_file(&kept.path, cx).is_none() {
                        this.open_recovered(kept, disk, window, cx);
                        this.restored_consoles += 1;
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn drop_recovery(&mut self, path: &std::path::Path) {
        self.saved_recovery.remove(path);
        if let Err(e) = self.drafts.drop_recovery(path) {
            tracing::warn!(error = %e, "could not drop a file's recovery copy");
        }
    }

    /// *Save as* turned a console into a file: its draft goes, the tab takes the file's name.
    fn became_file(&mut self, view: gpui_kit::EntityId, cx: &mut Context<Self>) {
        let profile = self.profile_key(cx);
        let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|t| t.query_view().is_some_and(|q| q.entity_id() == view))
        else {
            return;
        };
        let file = tab.query_view().and_then(|q| q.read(cx).file());
        if let Some(name) = file.map(|f| f.name()) {
            tab.title = name;
        }
        if let Some(slot) = tab.draft_slot.take() {
            let _ = self.drafts.delete(&profile, slot);
            self.saved_drafts.remove(&slot);
        }
        self.files.update(cx, |f, cx| f.reload(cx));
        cx.notify();
    }

    fn files_moved(
        &mut self,
        from: &std::path::Path,
        to: &std::path::Path,
        cx: &mut Context<Self>,
    ) {
        // Before the tabs are told: they read their bookmarks again.
        let key = |p: &std::path::Path| format!("file:{}", p.display());
        bookmarks_panel::change(cx, |marks| marks.rename(&key(from), &key(to)));
        for (ix, q, path) in self.file_tabs(cx) {
            let Some(new) = run_configs::moved(&path, from, to) else {
                continue;
            };
            self.drop_recovery(&path);
            q.update(cx, |q, cx| q.file_moved(new.clone(), cx));
            if let (Some(tab), Some(name)) = (self.tabs.get_mut(ix), new.file_name()) {
                tab.title = name.to_string_lossy().into_owned();
            }
        }
        cx.notify();
    }

    fn move_mappings(
        &mut self,
        from: &std::path::Path,
        to: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = crate::workspace_state::current(cx) else {
            return;
        };
        let moved = workspace.update(cx, |w, cx| {
            cx.notify();
            w.move_mappings(from, to)
        });
        if let Err(why) = moved {
            notify(
                window,
                cx,
                Notice::new(Severity::Warning, t!("mapping-not-saved"), why),
            );
        }
    }

    fn move_run_configs(
        &mut self,
        from: &std::path::Path,
        to: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let moved = self
            .run_configs
            .update(cx, |c, cx| c.script_moved(from, to, cx));
        if let Err(why) = moved {
            notify(
                window,
                cx,
                Notice::new(Severity::Warning, t!("run-config-not-moved"), why),
            );
        }
    }

    fn files_removed(&mut self, removed: &std::path::Path, cx: &mut Context<Self>) {
        // From the end, so closing a tab does not move the ones still to be looked at.
        for (ix, q, path) in self.file_tabs(cx).into_iter().rev() {
            if !path.starts_with(removed) {
                continue;
            }
            let keep = {
                let q = q.read(cx);
                q.tx_open() || q.file().is_some_and(|f| f.state() != FileState::Clean)
            };
            if keep {
                q.update(cx, |q, cx| q.file_removed(cx));
            } else {
                self.close_tab(ix, cx);
            }
        }
        cx.notify();
    }

    /// Whether a file at or under `path` is open with changes that are not saved.
    pub fn unsaved_under(&self, path: &std::path::Path, cx: &App) -> bool {
        self.file_tabs(cx).iter().any(|(_, q, p)| {
            p.starts_with(path)
                && q.read(cx)
                    .file()
                    .is_some_and(|f| f.state() != FileState::Clean)
        })
    }

    pub fn unsaved_files(&self, cx: &App) -> usize {
        self.file_tabs(cx)
            .iter()
            .filter(|(_, q, _)| {
                q.read(cx)
                    .file()
                    .is_some_and(|f| f.state() != FileState::Clean)
            })
            .count()
    }

    /// Keep the unsaved text of open files, so a crash or a quit does not lose it.
    /// The error, if one could not be kept.
    fn save_recoveries(&mut self, cx: &App) -> Option<String> {
        let mut unkept = None;
        for (_, q, path) in self.file_tabs(cx) {
            match q.read(cx).unsaved_file(cx) {
                Some(kept) => {
                    let hash = hash_text(&kept.text);
                    if self.saved_recovery.get(&path) != Some(&hash) {
                        match self.drafts.keep_recovery(&kept) {
                            Ok(()) => {
                                self.saved_recovery.insert(path, hash);
                            }
                            Err(e) => {
                                self.warn_unkept(&e);
                                unkept = Some(e.to_string());
                            }
                        }
                    }
                }
                None if self.saved_recovery.contains_key(&path) => self.drop_recovery(&path),
                None => {}
            }
        }
        unkept
    }

    /// The notice about text that is not kept goes when a question is about to say the same.
    pub fn dismiss_unkept(&self, window: &mut Window, cx: &mut App) {
        if let Some(why) = self.unkept() {
            let body = t!("unkept-body", why = why);
            crate::notify::dismiss(window, cx, &t!("unkept-title"), &body);
        }
    }

    /// Log it once, not every two seconds.
    fn warn_unkept(&self, e: &saveslot_store::StoreError) {
        if self.unkept.is_none() {
            tracing::warn!(error = %e, "could not keep typed text for the next start");
        }
    }

    /// The *Explorer | Files* switch above the left side.
    fn render_side(&self, cx: &mut Context<Self>) -> Div {
        let tabs = [
            ("side-explorer", t!("files-side-explorer"), false),
            ("side-files", t!("files-side-files"), true),
        ]
        .map(|(id, label, files)| {
            Button::new(id)
                .xsmall()
                .ghost()
                .selected(self.show_files == files)
                .label(label)
                .on_click(cx.listener(move |this, _, window, cx| this.show_side(files, window, cx)))
        });
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap(ui::space::XS)
                    .px(ui::space::SM)
                    .py(ui::space::XS)
                    .bg(cx.theme().sidebar)
                    .children(tabs),
            )
            .child(div().flex_1().min_h_0().child(if self.show_files {
                self.files.clone().into_any_element()
            } else {
                self.sidebar.clone().into_any_element()
            }))
    }

    fn set_active(&mut self, ix: usize) {
        self.active = Some(ix);
        if let Some(t) = self.tabs.get(ix) {
            self.nav.visit(t.id);
        }
    }

    fn navigate(&mut self, back: bool, cx: &mut Context<Self>) {
        let open: Vec<u64> = self.tabs.iter().map(|t| t.id).collect();
        let usable = |id: &u64| open.contains(id);
        let target = if back {
            self.nav.back(usable)
        } else {
            self.nav.forward(usable)
        };
        if let Some(ix) = target.and_then(|id| self.tabs.iter().position(|t| t.id == id)) {
            self.active = Some(ix);
            cx.notify();
        }
    }

    /// Shift twice is a shortcut, and GPUI takes selecting with Shift and a click for a press of
    /// Shift: two such selections would open the search.
    fn watch_shift_clicks(&mut self, window: &Window, cx: &mut Context<Self>) {
        let (here, this) = (window.window_handle(), cx.weak_entity());
        self._subs
            .push(cx.intercept_keystrokes(move |ev, window, cx| {
                if window.window_handle() != here {
                    return;
                }
                let clicked = this.update(cx, |this, _| std::mem::take(&mut this.shift_click));
                if ev.keystroke.key == "shift" && clicked.unwrap_or_default() {
                    cx.stop_propagation();
                }
            }));
    }

    /// The same for scrolling sideways with Shift. A grid keeps the event to itself, so it is
    /// caught on its way in.
    fn watch_shift_scrolls(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        canvas(
            |_, _, _| (),
            move |_, (), window, _| {
                window.on_mouse_event(move |ev: &ScrollEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && ev.modifiers == Modifiers::shift() {
                        this.update(cx, |this, _| this.shift_click = true).ok();
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    #[cfg(test)]
    pub fn navigate_for_test(&mut self, back: bool, cx: &mut Context<Self>) {
        self.navigate(back, cx)
    }

    fn remember_object(&mut self, id: &ObjectId) {
        self.recent.retain(|r| r != id);
        self.recent.insert(0, id.clone());
        self.recent.truncate(30);
    }

    pub(crate) fn open_search(
        &mut self,
        tab: PaletteTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<SearchPalette> {
        let favorites = self.sidebar.read(cx).favorites.clone();
        let configurations = self.run_configs.update(cx, |c, cx| {
            c.refresh(cx);
            c.listed().to_vec()
        });
        let to_run = ToRun {
            configurations,
            tools: cx.global::<AppState>().store.load_tools(),
        };
        let recent = self.recent.clone();
        let palette = open_palette(&self.conns, tab, favorites, recent, to_run, window, cx);
        self._subs.push(cx.subscribe_in(
            &palette,
            window,
            |this, _, PaletteEvent::Choose(t): &PaletteEvent, window, cx| {
                this.choose_target(t.clone(), window, cx)
            },
        ));
        palette
    }

    fn choose_target(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        close_palette(window, cx);
        match target {
            Target::Object(o) => self.go_to_object(&o, None, window, cx),
            Target::Source { object, line } => self.go_to_object(&object, Some(line), window, cx),
            Target::Action(name) => {
                if let Ok(action) = cx.build_action(&format!("saveslot::{name}"), None) {
                    window.defer(cx, move |window, cx| window.dispatch_action(action, cx));
                }
            }
            Target::Setting(label) => open_settings_for(label, window, cx),
            Target::File(path) => self.open_file(path, window, cx),
            Target::Symbol { path, offset } => self.open_file_at(path, Some(offset), window, cx),
            Target::RunConfiguration(chosen) => {
                let me = cx.entity();
                // Once the palette is gone: this may ask something in a dialog of its own.
                window.defer(cx, move |window, cx| {
                    me.update(cx, |w, cx| w.run_configuration(&chosen, window, cx))
                });
            }
            Target::ExternalTool(tool) => {
                let me = cx.entity();
                window.defer(cx, move |window, cx| {
                    me.update(cx, |w, cx| w.run_external_tool(&tool, window, cx))
                });
            }
        }
    }

    /// Open `o` (a relation's data, another object's source) and show it in the explorer. With a
    /// `line`, open the source at that line.
    pub fn go_to_object(
        &mut self,
        o: &ObjectRef,
        line: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.remember_object(&o.id);
        self.sidebar.update(cx, |s, cx| s.reveal_object(o, cx));
        // A `line` counts within the object's source, which is not where a file has it.
        if self.open_place(Some(&o.id), &o.name, None, window, cx) {
            return;
        }
        match (line, relation_kind_of(o.kind)) {
            (None, Some(kind)) => {
                let target = RelationRef {
                    database: o.database.clone(),
                    schema: o.schema.clone(),
                    name: o.name.clone(),
                    kind,
                };
                self.open_relation(target, SubView::Data, window, cx)
            }
            _ => {
                self.open_source(o.clone(), window, cx);
                if let Some(line) = line
                    && let Some(TabView::Source(v)) =
                        self.active.and_then(|a| self.tabs.get(a)).map(|t| &t.view)
                {
                    v.update(cx, |v, cx| v.go_to_line(line, cx));
                }
            }
        }
    }

    fn profile_key(&self, cx: &gpui_kit::App) -> String {
        self.conns.read(cx).profile.id.to_string()
    }

    /// Reopen the consoles (with their text and cursor) that were open when SaveSlot last ended,
    /// whether it quit, crashed or was killed.
    fn restore_consoles(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let profile = self.profile_key(cx);
        let drafts = self.drafts.load(&profile);
        self.next_draft_slot = self.drafts.next_slot(&profile, drafts.as_deref());
        // Not read, they may all be there still.
        let Some(drafts) = drafts else {
            return;
        };
        if drafts.is_empty() {
            return;
        }
        for d in drafts {
            self.open_console(
                d.database.clone(),
                Some(d.text.clone()),
                Some(d.slot),
                Some(d.title.clone()),
                window,
                cx,
            );
            if let Some(TabView::Query(q)) = self.tabs.last().map(|t| &t.view) {
                q.update(cx, |q, cx| q.set_caret(d.caret, window, cx));
            }
            self.saved_drafts.insert(d.slot, hash_text(&d.text));
            self.restored_consoles += 1;
        }
        // Start on the first restored console, not the last one opened.
        self.set_active(0);
        cx.notify();
    }

    /// Why typed text could not be kept for the next start, if any could not: leaving now loses it.
    pub fn unkept(&self) -> Option<&str> {
        self.unkept.as_deref()
    }

    /// Write the text of every console that changed (every 2 s, and when SaveSlot quits). An empty
    /// console has nothing to restore, so its draft is removed.
    pub fn save_drafts(&mut self, cx: &mut Context<Self>) {
        let mut unkept = self.save_recoveries(cx);
        let minutes = cx
            .global::<AppState>()
            .settings
            .user
            .history
            .snapshot_minutes;
        if minutes > 0 {
            let every = Duration::from_secs(minutes * 60);
            for t in &self.tabs {
                if let Some(q) = t.query_view() {
                    q.update(cx, |q, cx| q.snapshot_if_due(every, cx));
                }
            }
        }
        let profile = self.profile_key(cx);
        for t in &self.tabs {
            let (TabView::Query(q), Some(slot)) = (&t.view, t.draft_slot) else {
                continue;
            };
            let (text, caret, database) = {
                let q = q.read(cx);
                let (text, caret) = q.draft_text(cx);
                (text, caret, q.database.clone())
            };
            let h = hash_text(&text);
            if self.saved_drafts.get(&slot) == Some(&h) {
                continue;
            }
            let empty = text.trim().is_empty();
            let result = if empty {
                self.drafts.delete(&profile, slot)
            } else {
                self.drafts.save(&saveslot_store::Draft {
                    profile_id: profile.clone(),
                    slot,
                    database,
                    title: t.title.clone(),
                    text,
                    caret,
                })
            };
            match result {
                Ok(()) => {
                    self.saved_drafts.insert(slot, h);
                }
                // An emptied console has no text to lose.
                Err(e) if empty => tracing::debug!(error = %e, "could not remove a console draft"),
                Err(e) => {
                    self.warn_unkept(&e);
                    unkept = Some(e.to_string());
                }
            }
        }
        self.unkept = unkept;
    }

    /// Apply the history's age and size limits, off the UI thread.
    fn prune_history(&self, cx: &mut Context<Self>) {
        let limits = &cx.global::<AppState>().settings.user.history;
        let (days, bytes) = (limits.snapshot_days, limits.snapshot_max_mb * 1024 * 1024);
        let history = history_view::history(cx);
        cx.background_spawn(async move {
            if let Err(e) = history.prune(days, bytes, chrono::Utc::now().timestamp()) {
                tracing::warn!(error = %e, "could not prune the local history");
            }
        })
        .detach();
    }

    fn start_draft_saver(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.draft_task = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let saved = this.update_in(cx, |w, window, cx| {
                    let told = w.unkept.is_some();
                    w.save_drafts(cx);
                    if let Some(why) = w.unkept.as_ref().filter(|_| !told) {
                        let body = t!("unkept-body", why = why.as_str());
                        let notice = Notice::new(Severity::Warning, t!("unkept-title"), body);
                        notify(window, cx, notice);
                    }
                });
                if saved.is_err() {
                    break;
                }
            }
        }));
    }

    #[cfg(test)]
    pub fn set_sidebar_width_for_test(&mut self, w: f32, cx: &mut Context<Self>) {
        self.remember_sidebar_width(w, cx);
        self.panel_state = cx.new(|_| ResizableState::default());
        cx.notify();
    }

    fn remember_sidebar_width(&mut self, w: f32, cx: &mut Context<Self>) {
        if w > 1.0 {
            cx.global_mut::<AppState>().settings.state.sidebar_width = Some(w);
        }
    }

    /// Keep the switcher's items in step with the loaded database list.
    fn sync_database_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let conns = self.conns.read(cx);
        let names: Vec<DatabaseChoice> = conns
            .cache
            .databases
            .data()
            .map(|d| d.iter().map(|d| conns.database_choice(&d.name)).collect())
            .unwrap_or_default();
        if names.is_empty() || names == self.db_names {
            return;
        }
        let primary = self.conns.read(cx).primary_database();
        let ix = names
            .iter()
            .position(|n| n.name == primary)
            .map(IndexPath::new);
        self.db_names = names.clone();
        self.db_select.update(cx, |s, cx| {
            s.set_items(names, window, cx);
            s.set_selected_index(ix, window, cx);
        });
    }

    /// What the database switcher shows, and the name it stands for.
    #[cfg(test)]
    pub fn database_choice_for_test(&self, cx: &App) -> (String, String) {
        use gpui_kit::component::select::SelectItem as _;
        let name = self.db_select.read(cx).selected_value().cloned();
        let name = name.expect("a chosen database");
        let choice = self.db_names.iter().find(|c| c.name == name);
        (choice.expect("one of the choices").title().into(), name)
    }

    // ---- tabs ------------------------------------------------------------------------------

    /// Open a relation. An already-open relation focuses its tab instead of duplicating it.
    pub fn open_relation(
        &mut self,
        target: RelationRef,
        sub: SubView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Looked up for a folder only: it goes through the whole schema.
        let id = if self.conns.read(cx).runs_statements() {
            None
        } else {
            self.relation_id(&target, cx)
        };
        if self.open_place(id.as_ref(), &target.name, None, window, cx) {
            return;
        }
        if let Some(ix) = self.tabs.iter().position(|t| t.object() == Some(&target)) {
            if let Some(v) = self.tabs[ix].table_view() {
                v.update(cx, |t, cx| {
                    t.sub = sub;
                    cx.notify();
                });
            }
            self.set_active(ix);
        } else {
            self.create_table_tab(target, sub, window, cx);
        }
        cx.notify();
    }

    /// A new table tab for `target`, made active; its index.
    fn create_table_tab(
        &mut self,
        target: RelationRef,
        sub: SubView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let conns = self.conns.clone();
        let view = cx.new(|cx| TableTab::new(target.clone(), sub, conns, id, window, cx));
        self._subs.push(cx.subscribe_in(
            &view,
            window,
            |this, _, ev: &TableTabEvent, window, cx| match ev {
                TableTabEvent::Open(r) => this.open_relation(r.clone(), SubView::Data, window, cx),
                TableTabEvent::Modify(r) => this.modify_table(r.clone(), window, cx),
                TableTabEvent::OpenQuery { database, sql } => {
                    this.new_query_tab(database.clone(), Some(sql.clone()), window, cx)
                }
                TableTabEvent::Navigate {
                    target,
                    filters,
                    from,
                } => this.navigate_fk(target.clone(), filters.clone(), *from, window, cx),
                TableTabEvent::Back(tab) => {
                    if let Some(ix) = this.tabs.iter().position(|t| t.id == *tab) {
                        this.set_active(ix);
                        cx.notify();
                    }
                }
            },
        ));
        self.tabs.push(MainTab {
            id,
            title: target.name.clone(),
            view: TabView::Table(Box::new(target), view),
            dirty: false,
            draft_slot: None,
        });
        self.set_active(self.tabs.len() - 1);
        self.tabs.len() - 1
    }

    /// Foreign-key navigation: show `target` filtered to `filters` in the table's open tab, or in
    /// a new tab when there is none or the setting asks for one each time.
    /// Open "Search data…" on `database`, keeping the last search's results when it was on the
    /// same database.
    fn open_data_search(
        &mut self,
        database: &str,
        schema: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::data_search_view::{DataSearchEvent, DataSearchView, open_data_search};
        let view = match &self.data_search {
            Some(v) if v.read(cx).database() == database => {
                v.update(cx, |v, cx| v.choose_schema(schema, cx));
                v.clone()
            }
            _ => {
                let conns = self.conns.clone();
                let v = cx.new(|cx| DataSearchView::new(&conns, database, schema, window, cx));
                self._subs.push(cx.subscribe_in(
                    &v,
                    window,
                    |this, _, ev: &DataSearchEvent, window, cx| match ev {
                        DataSearchEvent::Open { target, filters } => {
                            window.close_dialog(cx);
                            // Tab ids start at 1: 0 is "no tab to go back to".
                            this.navigate_fk(target.clone(), filters.clone(), 0, window, cx);
                        }
                    },
                ));
                self.data_search = Some(v.clone());
                v
            }
        };
        open_data_search(view, window, cx);
    }

    #[cfg(test)]
    pub fn data_search_for_test(&self) -> Option<Entity<crate::data_search_view::DataSearchView>> {
        self.data_search.clone()
    }

    fn navigate_fk(
        &mut self,
        target: RelationRef,
        filters: Vec<saveslot_core::ValueFilter>,
        from: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let came_from = self
            .tabs
            .iter()
            .find(|t| t.id == from)
            .map(|t| (from, t.title.clone()));
        let new_tab = cx
            .global::<AppState>()
            .settings
            .user
            .data
            .fk_open_in_new_tab;
        let existing = (!new_tab)
            .then(|| self.tabs.iter().position(|t| t.object() == Some(&target)))
            .flatten();
        let ix = match existing {
            Some(ix) => {
                self.set_active(ix);
                ix
            }
            None => self.create_table_tab(target, SubView::Data, window, cx),
        };
        if let Some(view) = self.tabs.get(ix).and_then(|t| t.table_view()).cloned() {
            let data = view.update(cx, |t, cx| {
                t.sub = SubView::Data;
                cx.notify();
                t.data.clone()
            });
            data.update(cx, |d, cx| d.navigate_here(filters, came_from, window, cx));
        }
        cx.notify();
    }

    fn open_compare(
        &mut self,
        database: String,
        schema: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let conns = self.conns.clone();
        let title = format!("Compare {schema}");
        let view = cx.new(|cx| SchemaCompareTab::new(conns, database, schema, window, cx));
        self._subs.push(cx.subscribe_in(
            &view,
            window,
            |this, _, ev: &SchemaCompareEvent, window, cx| match ev {
                SchemaCompareEvent::OpenQuery { database, sql } => {
                    this.new_query_tab(database.clone(), Some(sql.clone()), window, cx)
                }
            },
        ));
        self.tabs.push(MainTab {
            id,
            title,
            view: TabView::Compare(view),
            dirty: false,
            draft_slot: None,
        });
        self.set_active(self.tabs.len() - 1);
        cx.notify();
    }

    fn open_diagram(
        &mut self,
        database: String,
        schema: String,
        table: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let conns = self.conns.clone();
        let title = format!("Diagram {}", table.as_deref().unwrap_or(&schema));
        let view = cx.new(|cx| DiagramTab::new(conns, database, schema, table, window, cx));
        self._subs.push(cx.subscribe_in(
            &view,
            window,
            |this, _, ev: &DiagramEvent, window, cx| match ev {
                DiagramEvent::Open { relation, sub } => {
                    this.open_relation(relation.clone(), *sub, window, cx)
                }
            },
        ));
        self.tabs.push(MainTab {
            id,
            title,
            view: TabView::Diagram(view),
            dirty: false,
            draft_slot: None,
        });
        self.set_active(self.tabs.len() - 1);
        cx.notify();
    }

    fn open_virtual_keys(&mut self, o: ObjectRef, window: &mut Window, cx: &mut Context<Self>) {
        let conns = self.conns.clone();
        let _dialog = crate::virtual_dialog::open_virtual_dialog(
            conns, o.database, o.schema, o.name, window, cx,
        );
        #[cfg(test)]
        {
            self.virtual_dialog = Some(_dialog);
        }
    }

    #[cfg(test)]
    pub fn virtual_dialog_for_test(&self) -> Entity<VirtualDialog> {
        self.virtual_dialog.clone().expect("an open dialog")
    }

    /// Read `schema` and keep its model in `saveslot.db`.
    fn save_snapshot(
        &mut self,
        database: String,
        schema: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let conns = self.conns.downgrade();
        let profile = self.conns.read(cx).profile.name.clone();
        let store = saveslot_store::ModelSnapshots::new(cx.global::<AppState>().db.clone());
        cx.spawn_in(window, async move |_, cx| {
            let tag = ActionTag::new(t!("action-snapshot", target = schema.clone()));
            let read =
                ProfileConnections::read_table_schema(&conns, cx, &database, &schema, &tag).await;
            let done = read
                .map_err(|e| crate::grid::error_text(&e))
                .and_then(|(session, read)| {
                    store
                        .save(
                            &profile,
                            &database,
                            session.info().engine,
                            &read,
                            chrono::Utc::now().timestamp(),
                        )
                        .map_err(|e| e.to_string())
                });
            cx.update(|window, cx| {
                let note = match done {
                    Ok(_) => Notification::success(format!("Saved a snapshot of {schema}.")),
                    Err(e) => Notification::error(format!("No snapshot was saved: {e}")),
                };
                window.push_notification(note, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Open a SQL generator tool window.
    fn open_generator(
        &mut self,
        database: String,
        schema: String,
        only: Option<(ObjectKind, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let conns = self.conns.clone();
        let title = format!("SQL of {schema}");
        let view = cx.new(|cx| GenerateTab::new(conns, database, schema, only, cx));
        self._subs.push(cx.subscribe_in(
            &view,
            window,
            |this, _, ev: &GenerateTabEvent, window, cx| match ev {
                GenerateTabEvent::OpenQuery { database, sql } => {
                    this.new_query_tab(database.clone(), Some(sql.clone()), window, cx)
                }
            },
        ));
        self.tabs.push(MainTab {
            id,
            title,
            view: TabView::Generate(view),
            dirty: false,
            draft_slot: None,
        });
        self.set_active(self.tabs.len() - 1);
        cx.notify();
    }

    fn new_routine(
        &mut self,
        database: &str,
        schema: &str,
        kind: ObjectKind,
        table: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let engine = self.conns.read(cx).session.info().engine;
        let table = table.unwrap_or("table_name");
        let text = saveslot_schema::routine::template(engine, kind, schema, table).map(|text| {
            // A trigger starts with a trigger function the schema already has.
            match self.trigger_function(database, schema, cx) {
                Some(name) if kind == ObjectKind::Trigger => {
                    text.replace("trigger_function()", &format!("{name}()"))
                }
                _ => text,
            }
        });
        match text {
            Ok(text) => self.open_routine(
                RoutineTarget::New {
                    database: database.to_owned(),
                    schema: schema.to_owned(),
                    kind,
                    text,
                },
                window,
                cx,
            ),
            Err(e) => crate::notify::notify(
                window,
                cx,
                crate::notify::Notice::new(
                    crate::notify::Severity::Error,
                    "Cannot start a new one",
                    e.to_string(),
                ),
            ),
        }
    }

    /// The name, quoted, of a function of `schema` that returns `trigger`.
    fn trigger_function(&self, database: &str, schema: &str, cx: &gpui_kit::App) -> Option<String> {
        let conns = self.conns.read(cx);
        let model = conns.models.get(database)?.model.as_deref()?;
        let found = model.schema(schema)?.objects.iter().find(|o| {
            matches!(&o.body, saveslot_model::Body::Routine(r)
                if r.returns.as_deref() == Some("trigger"))
        })?;
        let engine = conns.session.info().engine;
        saveslot_core::dialect_for(engine)
            .quote_ident(&found.meta.name)
            .ok()
    }

    /// Open (or focus) the editor of a routine, trigger or rule.
    pub fn open_routine(
        &mut self,
        target: RoutineTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let RoutineTarget::Existing(o) = &target
            && self.open_place(Some(&o.id), &o.name, None, window, cx)
        {
            return;
        }
        if let RoutineTarget::Existing(o) = &target
            && let Some(ix) = self
                .tabs
                .iter()
                .position(|t| matches!(&t.view, TabView::Routine(v) if v.read(cx).is_for(o)))
        {
            self.set_active(ix);
            cx.notify();
            return;
        }
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let conns = self.conns.clone();
        let view = cx.new(|cx| RoutineTab::new(target, conns, cx));
        self._subs.push(cx.subscribe_in(
            &view,
            window,
            move |this, view, ev: &RoutineTabEvent, window, cx| match ev {
                RoutineTabEvent::Run { database, sql } => {
                    this.new_query_tab(database.clone(), Some(sql.clone()), window, cx);
                    if let Some(q) = this.active_console() {
                        q.update(cx, |q, cx| q.run(RunScope::All, window, cx));
                    }
                }
                RoutineTabEvent::Record(start) => {
                    let editor = view.downgrade();
                    this.open_record_dialog((**start).clone(), None, editor, window, cx);
                }
                RoutineTabEvent::OpenBeside(o) => {
                    // The tab being read stays in front.
                    let front = this.active.and_then(|a| this.tabs.get(a)).map(|t| t.id);
                    this.open_routine(RoutineTarget::Existing(o.clone()), window, cx);
                    if let Some(ix) = this.tabs.iter().position(|t| Some(t.id) == front) {
                        this.set_active(ix);
                    }
                }
                RoutineTabEvent::Dirty(dirty) => {
                    let title = view.read(cx).title();
                    if let Some(t) = this.tabs.iter_mut().find(|t| t.id == id) {
                        t.dirty = *dirty;
                        t.title = title;
                    }
                    cx.notify();
                }
            },
        ));
        let (title, dirty) = {
            let v = view.read(cx);
            (v.title(), v.dirty())
        };
        self.tabs.push(MainTab {
            id,
            title,
            view: TabView::Routine(view),
            dirty,
            draft_slot: None,
        });
        self.set_active(self.tabs.len() - 1);
        cx.notify();
    }

    /// *Record run…* of the routine in front.
    fn record_run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse_without_server(cx) {
            return;
        }
        let routine = match self.active.and_then(|a| self.tabs.get(a)).map(|t| &t.view) {
            Some(TabView::Routine(v)) => Some(v.clone()),
            _ => None,
        };
        let asked = routine.map_or(Err(None), |v| v.update(cx, |v, cx| v.record(cx)));
        if let Err(why) = asked {
            Self::cannot_record(why, window, cx);
        }
    }

    fn cannot_record(why: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let why = why.unwrap_or_else(|| t!("record-nothing-open-hint"));
        let notice = Notice::new(Severity::Info, t!("record-nothing-open"), why);
        notify(window, cx, notice);
    }

    fn open_record_dialog(
        &mut self,
        start: RecordStart,
        last: Option<Filled>,
        editor: WeakEntity<RoutineTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dialog = record_dialog::open(start.clone(), last, self.conns.clone(), window, cx);
        self.record_started = Some(cx.subscribe_in(
            &dialog,
            window,
            move |this, _, ev: &RecordEvent, window, cx| {
                let RecordEvent::Start(ready) = ev;
                let (request, filled) = (**ready).clone();
                let origin = Origin {
                    start: start.clone(),
                    filled,
                    editor: editor.clone(),
                };
                this.open_recording(origin, request, window, cx);
            },
        ));
        #[cfg(test)]
        {
            self.record_dialog = Some(dialog.downgrade());
        }
    }

    fn open_recording(
        &mut self,
        origin: Origin,
        request: RecordRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = self.recording_title(&origin.start.name);
        let conns = self.conns.clone();
        let view = cx.new(|cx| RecordingTab::new(origin, request, conns, window, cx));
        self.show_recording(title, view, window, cx);
    }

    /// With a number when a tab has the name already: two runs side by side are told apart by it.
    fn recording_title(&self, name: &str) -> String {
        let mut title = t!("recording-title", name = name);
        let mut n = 1;
        while self.tabs.iter().any(|t| t.title == title) {
            n += 1;
            title = t!("recording-title-again", name = name, n = n);
        }
        title
    }

    pub(crate) fn show_recording(
        &mut self,
        title: String,
        view: Entity<RecordingTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        self._subs.push(cx.subscribe_in(
            &view,
            window,
            |this, view, ev: &RecordingEvent, window, cx| match ev {
                RecordingEvent::Again => this.record_again(&view.clone(), window, cx),
            },
        ));
        window.focus(&view.focus_handle(cx), cx);
        self.tabs.push(MainTab {
            id,
            title,
            view: TabView::Recording(view),
            dirty: false,
            draft_slot: None,
        });
        self.set_active(self.tabs.len() - 1);
        cx.notify();
    }

    /// The dialog again, filled in as it was. What is recorded is the text of the editor as it is
    /// now, or the last one if the editor was closed.
    fn record_again(
        &mut self,
        view: &Entity<RecordingTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let origin = &view.read(cx).origin;
        let (last, filled) = (origin.start.clone(), origin.filled.clone());
        let editor = origin.editor.clone();
        let still_open = editor.upgrade().filter(|v| {
            let mut open = self.tabs.iter();
            open.any(|t| matches!(&t.view, TabView::Routine(o) if o == v))
        });
        let start = match still_open {
            Some(v) => v.read(cx).record_start(cx),
            None => Ok(last),
        };
        match start {
            Ok(start) => self.open_record_dialog(start, Some(filled), editor, window, cx),
            Err(why) => Self::cannot_record(why, window, cx),
        }
    }

    /// Open (or focus) the read-only source tab of a model object.
    fn open_source(&mut self, object: ObjectRef, window: &mut Window, cx: &mut Context<Self>) {
        if self.open_place(Some(&object.id), &object.name, None, window, cx) {
            return;
        }
        let title = format!("{} (source)", object.name);
        if let Some(ix) = self.tabs.iter().position(|t| {
            t.title == title && matches!(&t.view, TabView::Source(v) if v.read(cx).is_for(&object))
        }) {
            self.set_active(ix);
            cx.notify();
            return;
        }
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let conns = self.conns.clone();
        let view = cx.new(|cx| SourceTab::new(object, conns, cx));
        self._subs.push(cx.subscribe_in(
            &view,
            window,
            |this, _, ev: &SourceTabEvent, window, cx| match ev {
                SourceTabEvent::Edit(o) => {
                    this.open_routine(RoutineTarget::Existing(o.clone()), window, cx)
                }
                SourceTabEvent::OpenQuery { database, sql } => {
                    this.new_query_tab(database.clone(), Some(sql.clone()), window, cx)
                }
            },
        ));
        self.tabs.push(MainTab {
            id,
            title,
            view: TabView::Source(view),
            dirty: false,
            draft_slot: None,
        });
        self.set_active(self.tabs.len() - 1);
        cx.notify();
    }

    fn push_tab(&mut self, title: String, view: TabView, cx: &mut Context<Self>) {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        self.tabs.push(MainTab {
            id,
            title,
            view,
            dirty: false,
            draft_slot: None,
        });
        self.set_active(self.tabs.len() - 1);
        cx.notify();
    }

    /// Open (or focus) what could not be read from a DDL folder. A data source with a server has
    /// no such thing.
    pub fn open_problems(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.conns.read(cx).runs_statements() {
            return;
        }
        let existing = self
            .tabs
            .iter()
            .enumerate()
            .find_map(|(ix, t)| match &t.view {
                TabView::Problems(v) => Some((ix, v.clone())),
                _ => None,
            });
        let view = match existing {
            Some((ix, view)) => {
                self.set_active(ix);
                view
            }
            None => {
                let conns = self.conns.clone();
                let view = cx.new(|cx| DdlProblemsTab::new(conns, cx));
                self._subs.push(cx.subscribe_in(
                    &view,
                    window,
                    |this, _, ProblemsEvent::Open { path, line }, window, cx| {
                        this.open_report(path.clone(), *line, window, cx);
                    },
                ));
                self.push_tab(
                    t!("ddl-problems-title"),
                    TabView::Problems(view.clone()),
                    cx,
                );
                view
            }
        };
        window.focus(&view.focus_handle(cx), cx);
        cx.notify();
    }

    /// Show the line a report of a DDL folder is about.
    fn open_report(
        &mut self,
        path: PathBuf,
        line: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.conns.read(cx).folder_root().map(PathBuf::from) else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let file = cx
                .background_spawn(async move { report_file(&root, path) })
                .await;
            this.update_in(cx, |this, window, cx| match file {
                Ok(path) => this.open_file_line(path, line, window, cx),
                Err(why) => notify(
                    window,
                    cx,
                    Notice::new(Severity::Error, t!("file-not-opened"), why),
                ),
            })
            .ok();
        })
        .detach();
    }

    /// Open (or focus) the dependencies view of a model object.
    fn open_dependencies(&mut self, object: ObjectRef, cx: &mut Context<Self>) {
        let existing = self
            .tabs
            .iter()
            .position(|t| matches!(&t.view, TabView::Deps(v) if v.read(cx).is_for(&object)));
        if let Some(ix) = existing {
            self.set_active(ix);
            cx.notify();
            return;
        }
        let title = format!("{} (dependencies)", object.name);
        let conns = self.conns.clone();
        let view = cx.new(|cx| DepsTab::new(conns, object, cx));
        self.push_tab(title, TabView::Deps(view), cx);
    }

    /// Open (or focus) the template editor, previewing on the active grid's rows when there is one.
    pub fn open_templates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self
            .tabs
            .iter()
            .position(|t| matches!(t.view, TabView::Template(_)))
        {
            self.set_active(ix);
            cx.notify();
            return;
        }
        let sample = self
            .active
            .and_then(|a| self.tabs.get(a))
            .and_then(|t| match &t.view {
                TabView::Table(_, v) => {
                    let data = v.read(cx).data.clone();
                    data.read(cx).template_sample(cx)
                }
                TabView::Query(q) => q.read(cx).template_sample(cx),
                _ => None,
            })
            .unwrap_or_else(crate::template_tab::Sample::builtin);
        let view = cx.new(|cx| crate::template_tab::TemplateTab::new(sample, window, cx));
        self.push_tab("Templates".into(), TabView::Template(view), cx);
    }

    #[cfg(test)]
    pub fn open_admin_for_test(
        &mut self,
        database: String,
        view: saveslot_model::AdminView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_admin(database, view, window, cx);
    }

    /// Open (or focus) an administration view of a database.
    fn open_admin(
        &mut self,
        database: String,
        view: saveslot_model::AdminView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existing = self.tabs.iter().position(|t| {
            matches!(&t.view, TabView::Admin(v) if {
                let v = v.read(cx);
                v.database() == database && v.view_kind() == view
            })
        });
        if let Some(ix) = existing {
            self.set_active(ix);
            if let TabView::Admin(v) = &self.tabs[ix].view {
                v.update(cx, |a, cx| a.refresh(cx));
            }
            cx.notify();
            return;
        }
        let conns = self.conns.clone();
        let db = database.clone();
        let tab = cx.new(|cx| AdminTab::new(conns, db, view, window, cx));
        self._subs.push(
            cx.subscribe_in(
                &tab,
                window,
                |this, _, ev: &AdminEvent, window, cx| match ev {
                    AdminEvent::OpenInConsole { database, sql } => {
                        this.open_console(
                            database.clone(),
                            Some(sql.clone()),
                            None,
                            None,
                            window,
                            cx,
                        );
                    }
                    AdminEvent::Explain { database, sql } => {
                        this.open_console(
                            database.clone(),
                            Some(sql.clone()),
                            None,
                            None,
                            window,
                            cx,
                        );
                        if let Some(TabView::Query(q)) = this.tabs.last().map(|t| &t.view) {
                            q.update(cx, |q, cx| q.explain(false, window, cx));
                        }
                    }
                },
            ),
        );
        self.push_tab(
            format!("{} ({database})", view.title()),
            TabView::Admin(tab),
            cx,
        );
    }

    /// Open (or focus) the job list of a database.
    fn open_jobs(&mut self, database: String, cx: &mut Context<Self>) {
        let existing = self
            .tabs
            .iter()
            .position(|t| matches!(&t.view, TabView::Jobs(v) if v.read(cx).database() == database));
        if let Some(ix) = existing {
            self.set_active(ix);
            if let TabView::Jobs(v) = &self.tabs[ix].view {
                v.update(cx, |j, cx| j.refresh(cx));
            }
            cx.notify();
            return;
        }
        let conns = self.conns.clone();
        let db = database.clone();
        let view = cx.new(|cx| JobsTab::new(conns, db, cx));
        self.push_tab(format!("Jobs ({database})"), TabView::Jobs(view), cx);
    }

    /// Copy an object's DDL to the clipboard, saying so (or why not).
    fn copy_ddl(&mut self, object: ObjectRef, window: &mut Window, cx: &mut Context<Self>) {
        let fetch = fetch_source(&self.conns, &object, cx);
        cx.spawn_in(window, async move |_, cx| {
            let res = fetch.await;
            cx.update(|window, cx| {
                let notice = match res {
                    Ok(text) => {
                        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(text));
                        Notice::new(Severity::Success, "DDL copied", object.name.clone())
                    }
                    Err(e) => Notice::new(Severity::Error, "Could not copy the DDL", e),
                };
                notify(window, cx, notice);
            })
            .ok();
        })
        .detach();
    }

    /// Open a new SQL editor tab bound to `database`, optionally prefilled.
    pub fn tab_infos(&self, _cx: &gpui_kit::App) -> Vec<TabInfo> {
        self.tabs
            .iter()
            .enumerate()
            .map(|(i, t)| TabInfo {
                id: t.id,
                title: t.title.clone(),
                is_console: matches!(t.view, TabView::Query(_)),
                active: self.active == Some(i),
            })
            .collect()
    }

    fn active_console(&self) -> Option<Entity<QueryTab>> {
        match &self.tabs.get(self.active?)?.view {
            TabView::Query(q) => Some(q.clone()),
            TabView::Table(..)
            | TabView::Source(_)
            | TabView::Deps(_)
            | TabView::Jobs(_)
            | TabView::Admin(_)
            | TabView::Template(_)
            | TabView::Routine(_)
            | TabView::Generate(_)
            | TabView::Compare(_)
            | TabView::Diagram(_)
            | TabView::Problems(_)
            | TabView::Recording(_) => None,
        }
    }

    /// Run the active console on the session of console `owner` (shared transaction).
    pub fn attach_active_console(
        &mut self,
        owner: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let q = self.active_console().ok_or("Select a console first.")?;
        q.update(cx, |q, cx| q.attach_to(owner, window, cx))
    }

    pub fn detach_active_console(&mut self, cx: &mut Context<Self>) {
        if let Some(q) = self.active_console() {
            q.update(cx, |q, cx| q.detach(cx));
        }
    }

    pub fn new_query_tab(
        &mut self,
        database: String,
        sql: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let slot = self.next_draft_slot;
        self.next_draft_slot += 1;
        // Never given again: a run configuration may still name it.
        if let Err(e) = self.drafts.note_slot(&self.profile_key(cx), slot) {
            tracing::warn!(error = %e, "could not note a console's number");
        }
        self.open_console(database, sql, Some(slot), None, window, cx);
    }

    /// Open a console tab. `title` is kept from a restored draft; otherwise it is numbered.
    fn open_console(
        &mut self,
        database: String,
        sql: Option<String>,
        draft_slot: Option<i64>,
        title: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A kept draft can name a database of the server its profile was for before. A folder is
        // one database, and offers no other choice.
        let database = {
            let c = self.conns.read(cx);
            if c.runs_statements() {
                database
            } else {
                c.primary_database()
            }
        };
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        // Only consoles are numbered; a file tab is named after its file.
        self.query_counter += usize::from(draft_slot.is_some());
        let title = title.unwrap_or_else(|| format!("console {}", self.query_counter));
        let conns = self.conns.clone();
        let view = cx.new(|cx| QueryTab::new(conns, id, database, sql, window, cx));
        view.update(cx, |q, _| q.param_slot = draft_slot);
        self._subs.push(
            cx.subscribe_in(
                &view,
                window,
                |this, q, ev: &QueryEvent, window, cx| match ev {
                    QueryEvent::CommittedForClose(id) => this.close_tab_by_id(*id, cx),
                    QueryEvent::FileSaved(path) => this.drop_recovery(path),
                    QueryEvent::FileBound => this.became_file(q.entity_id(), cx),
                    QueryEvent::ShowHistory => {
                        if let Some(key) = q.read(cx).history_key(cx) {
                            this.show_history(key, window, cx);
                        }
                    }
                    QueryEvent::SwitchSource { profile, path } => this.disconnect_to(
                        Some((*profile, After::File(path.clone()))),
                        false,
                        window,
                        cx,
                    ),
                    QueryEvent::DdlExecuted { database, schemas } => {
                        // The sidebar reloads the expanded stale nodes; collapsed ones load when opened.
                        this.conns
                            .update(cx, |c, cx| c.ddl_executed(database, schemas.as_deref(), cx));
                    }
                    QueryEvent::OpenObject(o) => this.go_to_object(o, None, window, cx),
                    QueryEvent::OpenTableDialog(target) => {
                        if !this.refuse_without_server(cx) {
                            this.table_dialog(target.clone(), window, cx)
                        }
                    }
                    QueryEvent::OpenInNewTab { database, sql } => {
                        this.new_query_tab(database.clone(), Some(sql.clone()), window, cx)
                    }
                },
            ),
        );
        view.update(cx, |q, cx| q.reload_marks(cx));
        let focus = view.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self.tabs.push(MainTab {
            id,
            title,
            view: TabView::Query(view),
            dirty: false,
            draft_slot,
        });
        self.set_active(self.tabs.len() - 1);
        cx.notify();
    }

    /// See [`ProfileConnections::refuse_without_server`].
    fn refuse_without_server(&self, cx: &mut Context<Self>) -> bool {
        self.conns.update(cx, |c, cx| c.refuse_without_server(cx))
    }

    /// New query tab on the primary database (toolbar button / `Ctrl+T`).
    pub fn new_default_query_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let db = self.conns.read(cx).primary_database();
        self.new_query_tab(db, None, window, cx);
    }

    /// Close a tab, asking first when its SQL session has an open transaction.
    pub fn request_close_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        // A table tab with pending edits asks what to do with them first.
        if let Some(data) = self
            .tabs
            .get(ix)
            .and_then(|t| t.table_view())
            .map(|v| v.read(cx).data.clone())
            && data.read(cx).pending_count(cx) > 0
        {
            let (me, id) = (cx.entity(), self.tabs[ix].id);
            data.update(cx, |d, cx| {
                d.guard_pending(
                    window,
                    cx,
                    std::rc::Rc::new(move |_, _, cx| {
                        me.update(cx, |w, cx| w.close_tab_by_id(id, cx))
                    }),
                );
            });
            return;
        }
        if let Some(t) = self.tabs.get(ix)
            && let Some(v) = t.table_view()
            && v.read(cx).structure.read(cx).editing_dirty(cx)
        {
            let (me, id, title) = (cx.entity(), t.id, t.title.clone());
            window.open_alert_dialog(cx, move |alert, _, _| {
                let me = me.clone();
                alert
                    .title(format!("Close {title}?"))
                    .description(
                        "Your changes to the table have not been run. Closing discards them.",
                    )
                    .ok_text("Close")
                    .ok_variant(gpui_kit::component::button::ButtonVariant::Danger)
                    .show_cancel(true)
                    .on_ok(move |_, _, cx| {
                        me.update(cx, |w, cx| w.close_tab_by_id(id, cx));
                        true
                    })
            });
            return;
        }
        if let Some(t) = self.tabs.get(ix)
            && let TabView::Routine(v) = &t.view
            && v.read(cx).dirty()
        {
            let (me, id, title) = (cx.entity(), t.id, t.title.clone());
            window.open_alert_dialog(cx, move |alert, _, _| {
                let me = me.clone();
                alert
                    .title(format!("Close {title}?"))
                    .description("Changes that are not compiled are discarded when you close it.")
                    .ok_text("Close")
                    .ok_variant(gpui_kit::component::button::ButtonVariant::Danger)
                    .show_cancel(true)
                    .on_ok(move |_, _, cx| {
                        me.update(cx, |w, cx| w.close_tab_by_id(id, cx));
                        true
                    })
            });
            return;
        }
        let Some(q) = self.tabs.get(ix).and_then(|t| t.query_view().cloned()) else {
            return self.close_tab(ix, cx);
        };
        // Unapplied edits in its results (Phase 12j): discard them first, then close as usual.
        let n = q.read(cx).pending_result_changes(cx);
        if n > 0 {
            let (me, id) = (cx.entity(), self.tabs[ix].id);
            return guard_result_changes(window, cx, n, move |window, cx| {
                q.update(cx, |q, cx| q.discard_all_result_changes(cx));
                me.update(cx, |w, cx| {
                    if let Some(ix) = w.tabs.iter().position(|t| t.id == id) {
                        w.request_close_tab(ix, window, cx);
                    }
                });
            });
        }
        // A file with unsaved changes asks before they go.
        if q.read(cx)
            .file()
            .is_some_and(|f| f.state() != FileState::Clean)
        {
            let (me, id, title) = (cx.entity(), self.tabs[ix].id, self.tabs[ix].title.clone());
            window.open_alert_dialog(cx, move |alert, _, _| {
                let (me, q) = (me.clone(), q.clone());
                alert
                    .title(t!("file-close-title", name = title.clone()))
                    .description(t!("file-close-body"))
                    .ok_text(t!("file-discard"))
                    .ok_variant(ButtonVariant::Danger)
                    .show_cancel(true)
                    .on_ok(move |_, window, cx| {
                        q.update(cx, |q, cx| q.discard_file_changes(window, cx));
                        me.update(cx, |w, cx| {
                            if let Some(ix) = w.tabs.iter().position(|t| t.id == id) {
                                w.request_close_tab(ix, window, cx);
                            }
                        });
                        true
                    })
            });
            return;
        }
        if !q.read(cx).tx_open() {
            // A console with a script in it would lose the draft on close: ask first.
            if self.tabs[ix].draft_slot.is_some() && !q.read(cx).draft_text(cx).0.trim().is_empty()
            {
                let (me, id, title) = (cx.entity(), self.tabs[ix].id, self.tabs[ix].title.clone());
                window.open_alert_dialog(cx, move |alert, _, _| {
                    let me = me.clone();
                    alert
                        .title(format!("Close {title}?"))
                        .description("The script in this console is discarded when you close it.")
                        .ok_text("Close")
                        .ok_variant(gpui_kit::component::button::ButtonVariant::Danger)
                        .show_cancel(true)
                        .on_ok(move |_, _, cx| {
                            me.update(cx, |w, cx| w.close_tab_by_id(id, cx));
                            true
                        })
                });
                return;
            }
            return self.close_tab(ix, cx);
        }
        let (me, id) = (cx.entity(), self.tabs[ix].id);
        // A failed transaction can only be rolled back.
        let failed = q.read(cx).tx == TxStatus::Failed;
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (me, q, q_commit) = (me.clone(), q.clone(), q.clone());
            // Cancel comes first, so it has the focus; the key context leaves Enter to whichever
            // button has it (ADR-013).
            let footer = h_flex()
                .key_context("AlertDialogButtons")
                .flex_wrap()
                .justify_end()
                .gap(crate::ui::space::SM)
                .child(
                    Button::new("tx-close-cancel")
                        .debug_selector(|| "tx-close-cancel".into())
                        .label("Cancel")
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .child(
                    Button::new("tx-close-rollback")
                        .debug_selector(|| "tx-close-rollback".into())
                        .label("Rollback")
                        .danger()
                        .on_click(move |_, window, cx| {
                            window.close_dialog(cx);
                            q.update(cx, |q, cx| q.rollback_and_close_session(cx));
                            me.update(cx, |w, cx| w.close_tab_by_id(id, cx));
                        }),
                )
                .when(!failed, |footer| {
                    footer.child(
                        Button::new("tx-close-commit")
                            .debug_selector(|| "tx-close-commit".into())
                            .label("Commit and close")
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                q_commit.update(cx, |q, cx| q.commit_and_close(window, cx));
                            }),
                    )
                });
            alert
                .title("Open transaction")
                .description(if failed {
                    "This tab's transaction has failed. Roll it back before closing."
                } else {
                    "This tab has an open transaction. Roll it back, or commit it, before closing."
                })
                .footer(footer)
        });
    }

    pub fn request_close_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(a) = self.active {
            self.request_close_tab(a, window, cx);
        }
    }

    fn close_tab_by_id(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(ix) = self.tabs.iter().position(|t| t.id == id) {
            self.close_tab(ix, cx);
        }
    }

    /// Close the tabs of objects a drop removed: what they show is no longer there.
    fn close_dropped(&mut self, database: &str, gone: &[Gone], cx: &mut Context<Self>) {
        // A dropped routine may share its name with a table that stays.
        let same_object = |o: &ObjectRef| {
            o.database == database
                && gone.iter().any(|g| match &g.id {
                    Some(id) => *id == o.id,
                    None => g.schema == o.schema && g.name == o.name && g.kind == o.kind,
                })
        };
        let stale: Vec<u64> = self
            .tabs
            .iter()
            .filter(|t| match &t.view {
                TabView::Table(r, _) => {
                    r.database == database
                        && gone.iter().any(|g| {
                            g.kind.is_relation() && g.schema == r.schema && g.name == r.name
                        })
                }
                TabView::Source(v) => same_object(v.read(cx).object()),
                TabView::Deps(v) => same_object(v.read(cx).object()),
                // One with changes that are not compiled stays: they are nowhere else.
                TabView::Routine(v) => {
                    let v = v.read(cx);
                    !v.dirty() && v.object().is_some_and(|o| same_object(&o))
                }
                TabView::Query(_)
                | TabView::Jobs(_)
                | TabView::Admin(_)
                | TabView::Template(_)
                | TabView::Generate(_)
                | TabView::Compare(_)
                | TabView::Diagram(_)
                | TabView::Problems(_)
                | TabView::Recording(_) => false,
            })
            .map(|t| t.id)
            .collect();
        for id in stale {
            self.close_tab_by_id(id, cx);
        }
    }

    pub fn close_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        let file = self.tabs[ix]
            .query_view()
            .and_then(|q| q.read(cx).file().map(|f| f.path.clone()));
        if let Some(path) = file {
            self.drop_recovery(&path);
        }
        if let Some(q) = self.tabs[ix].query_view().cloned() {
            q.update(cx, |q, cx| {
                q.snapshot(saveslot_store::SnapshotReason::Manual, cx)
            });
            // A later console may get the same number: its bookmarks go with this one.
            if let Some(key) = q.read(cx).history_key(cx)
                && key.starts_with("console:")
            {
                bookmarks_panel::change(cx, |marks| {
                    let before = marks.items.len();
                    marks.items.retain(
                        |b| !matches!(&b.target, BookmarkTarget::Line { key: k, .. } if *k == key),
                    );
                    marks.items.len() != before
                });
            }
        }
        let closed = self.tabs.remove(ix);
        let open: Vec<u64> = self.tabs.iter().map(|t| t.id).collect();
        self.nav.retain(|id| open.contains(id));
        // Closing a console on purpose discards its draft; quitting or crashing keeps it.
        if let Some(slot) = closed.draft_slot {
            let _ = self.drafts.delete(&self.profile_key(cx), slot);
            let _ = saveslot_store::ParamStore::new(cx.global::<AppState>().db.clone())
                .forget(&self.profile_key(cx), slot);
            self.saved_drafts.remove(&slot);
        }
        // The tab's dedicated data session goes with it, and its detail split's.
        self.conns.update(cx, |c, cx| {
            c.close_data_session(closed.id, cx);
            c.close_data_session(crate::data_tab::detail_tab_id(closed.id), cx);
        });
        self.active = match (self.active, self.tabs.len()) {
            (_, 0) => None,
            (Some(a), _) if a > ix => Some(a - 1),
            (Some(a), n) => Some(a.min(n - 1)),
            (None, _) => None,
        };
        cx.notify();
    }

    #[cfg(test)]
    pub fn close_active_tab(&mut self, cx: &mut Context<Self>) {
        if let Some(a) = self.active {
            self.close_tab(a, cx);
        }
    }

    /// Reorder: move the active tab one position left (-1) or right (+1).
    pub fn move_active_tab(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(a) = self.active else { return };
        let to = a as isize + delta;
        if to < 0 || to >= self.tabs.len() as isize {
            return;
        }
        self.tabs.swap(a, to as usize);
        self.set_active(to as usize);
        cx.notify();
    }

    pub fn select_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.tabs.len() {
            self.set_active(ix);
            cx.notify();
        }
    }

    /// Open the drop dialog, unless edits are waiting to be applied (a drop could make them
    /// impossible to apply).
    pub fn drop_object(&mut self, target: ObjectRef, window: &mut Window, cx: &mut Context<Self>) {
        if self.first_pending(cx).is_some() || self.pending_result_changes(cx) > 0 {
            return crate::notify::notify(
                window,
                cx,
                crate::notify::Notice::new(
                    crate::notify::Severity::Warning,
                    "Pending changes",
                    "Apply or discard your pending changes before dropping anything.",
                ),
            );
        }
        crate::drop_dialog::open_drop_dialog(self.conns.clone(), target, window, cx);
    }

    /// "New table…": the table form in a dialog.
    pub fn table_dialog(
        &mut self,
        target: crate::table_dialog::TableTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        crate::table_dialog::open_table_dialog(self.conns.clone(), target, window, cx);
    }

    /// Pending data edits, in table tabs or in query results.
    fn has_pending_data(&self, cx: &gpui_kit::App) -> bool {
        self.first_pending(cx).is_some() || self.pending_result_changes(cx) > 0
    }

    /// "Modify table…": the table's tab, its Structure view turned into the table form
    /// (ADR-071). Changing a table waits until pending data edits are applied: they could stop
    /// fitting it. A form already open keeps its edits.
    pub fn modify_table(&mut self, r: RelationRef, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_pending_data(cx) {
            return crate::notify::notify(
                window,
                cx,
                crate::notify::Notice::new(
                    crate::notify::Severity::Warning,
                    "Pending changes",
                    "Apply or discard your pending changes before changing a table.",
                ),
            );
        }
        self.open_relation(r.clone(), SubView::Structure, window, cx);
        let Some(structure) = self
            .tabs
            .iter()
            .find(|t| t.object() == Some(&r))
            .and_then(|t| t.table_view())
            .map(|v| v.read(cx).structure.clone())
        else {
            return;
        };
        let me = cx.entity().downgrade();
        let blocker: crate::table_dialog::Blocker = std::rc::Rc::new(move |cx| {
            me.upgrade()
                .is_some_and(|w| w.read(cx).has_pending_data(cx))
        });
        let (editor, new) = structure.update(cx, |s, cx| s.start_edit(blocker, window, cx));
        if !new {
            return;
        }
        // A rename closes the old name's tab (it emits `Dropped` right after this event), so
        // the table is opened again under its new name.
        self._subs.push(cx.subscribe_in(
            &editor,
            window,
            move |this, _, ev: &crate::table_dialog::TableEditorEvent, window, cx| {
                if let crate::table_dialog::TableEditorEvent::Done {
                    renamed: Some(name),
                } = ev
                {
                    let renamed = RelationRef {
                        name: name.clone(),
                        ..r.clone()
                    };
                    this.open_relation(renamed, SubView::Structure, window, cx);
                }
            },
        ));
    }

    /// Table forms in Structure tabs holding edits that have not run.
    pub fn table_edits(&self, cx: &gpui_kit::App) -> usize {
        self.tabs
            .iter()
            .filter_map(|t| t.table_view())
            .filter(|v| v.read(cx).structure.read(cx).editing_dirty(cx))
            .count()
    }

    /// Open an object dialog. Changing something waits until pending edits are applied: they
    /// could stop fitting it.
    pub fn object_dialog(
        &mut self,
        target: ObjectTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pending = self.first_pending(cx).is_some() || self.pending_result_changes(cx) > 0;
        if target.modifies() && pending {
            return crate::notify::notify(
                window,
                cx,
                crate::notify::Notice::new(
                    crate::notify::Severity::Warning,
                    "Pending changes",
                    "Apply or discard your pending changes before changing anything.",
                ),
            );
        }
        crate::object_dialog::open_object_dialog(self.conns.clone(), target, window, cx);
    }

    // ---- disconnect --------------------------------------------------------------------------

    /// Disconnect, asking first when a query is running.
    /// The first table tab holding unapplied edits.
    pub fn first_pending(
        &self,
        cx: &gpui_kit::App,
    ) -> Option<gpui_kit::Entity<crate::data_tab::DataTab>> {
        self.tabs
            .iter()
            .filter_map(|t| t.table_view().map(|v| v.read(cx).data.clone()))
            .find(|d| d.read(cx).pending_count(cx) > 0)
    }

    /// Unapplied edits in the consoles' query results (Phase 12j).
    pub fn pending_result_changes(&self, cx: &gpui_kit::App) -> usize {
        self.tabs
            .iter()
            .filter_map(|t| t.query_view())
            .map(|q| q.read(cx).pending_result_changes(cx))
            .sum()
    }

    /// Routine editors holding changes that are not compiled.
    pub fn uncompiled(&self, cx: &gpui_kit::App) -> usize {
        self.tabs
            .iter()
            .filter(|t| matches!(&t.view, TabView::Routine(v) if v.read(cx).dirty()))
            .count()
    }

    pub fn discard_all_result_changes(&mut self, cx: &mut Context<Self>) {
        for q in self.tabs.iter().filter_map(|t| t.query_view().cloned()) {
            q.update(cx, |q, cx| q.discard_all_result_changes(cx));
        }
    }

    #[cfg(test)]
    pub fn pending_changes(&self, cx: &gpui_kit::App) -> usize {
        self.tabs
            .iter()
            .filter_map(|t| t.table_view())
            .map(|v| v.read(cx).data.read(cx).pending_count(cx))
            .sum()
    }

    pub fn disconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.disconnect_to(None, false, window, cx);
    }

    /// Disconnect, then connect to `next`'s data source and show what is to be shown there. With
    /// `agreed` the user has said yes to it, and is only asked about what would be lost.
    fn disconnect_to(
        &mut self,
        next: Option<(uuid::Uuid, After)>,
        agreed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let n = self.pending_result_changes(cx);
        if n > 0 {
            let me = cx.entity();
            return guard_result_changes(window, cx, n, move |window, cx| {
                me.update(cx, |w, cx| {
                    w.discard_all_result_changes(cx);
                    w.disconnect_to(next.clone(), agreed, window, cx);
                });
            });
        }
        if let Some(data) = self.first_pending(cx) {
            let me = cx.entity();
            data.update(cx, |d, cx| {
                d.guard_pending(
                    window,
                    cx,
                    std::rc::Rc::new(move |_, _, cx| {
                        me.update(cx, |w, cx| w.do_disconnect(next.clone(), cx))
                    }),
                );
            });
            return;
        }
        let tx_open = self
            .tabs
            .iter()
            .any(|t| t.query_view().is_some_and(|q| q.read(cx).tx_open()));
        self.save_drafts(cx);
        let nothing_to_lose = self.unkept().is_none()
            && self.uncompiled(cx) == 0
            && self.table_edits(cx) == 0
            && !tx_open
            && !self.conns.read(cx).busy();
        if agreed && nothing_to_lose {
            return self.do_disconnect(next, cx);
        }
        self.dismiss_unkept(window, cx);
        // Asked otherwise: the button sits next to harmless view buttons and closes every tab.
        let conns = self.conns.read(cx);
        let title = format!("Disconnect from {}?", conns.profile.name);
        let description = if let Some(why) = self.unkept() {
            t!("unkept-disconnect", why = why)
        } else if self.uncompiled(cx) > 0 {
            "Changes in a routine editor are not compiled. Disconnecting discards them.".to_owned()
        } else if self.table_edits(cx) > 0 {
            "Changes to a table have not been run. Disconnecting discards them.".to_owned()
        } else if conns.busy() || tx_open {
            "A query is running or a transaction is open. Disconnecting will stop and roll it back."
                .to_owned()
        } else {
            "All tabs of this connection close. Query consoles are saved and reopen when you connect again."
                .to_owned()
        };
        let me = cx.entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (me, next) = (me.clone(), next.clone());
            alert
                .title(title.clone())
                .description(description.clone())
                .ok_text("Disconnect")
                .ok_variant(ButtonVariant::Danger)
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    me.update(cx, |w, cx| w.do_disconnect(next.clone(), cx));
                    true
                })
        });
    }

    /// Disconnect without confirmation.
    #[cfg(test)]
    pub fn disconnect_now(&mut self, cx: &mut Context<Self>) {
        self.do_disconnect(None, cx);
    }

    fn do_disconnect(&mut self, next: Option<(uuid::Uuid, After)>, cx: &mut Context<Self>) {
        self.save_drafts(cx);
        self.conns.update(cx, |c, _| c.close());
        cx.emit(match next {
            None => MainWindowEvent::Closed,
            Some((profile, after)) => MainWindowEvent::SwitchTo { profile, after },
        });
    }
}

impl Focusable for MainWindow {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The tab strip's box: chrome colour, ruled below. A div's own border is painted after its
/// children, so in the pixel themes (2 px rule) the rule is a child drawn before the tab row; the
/// selected tab then covers it and joins the content below.
fn tab_strip_frame(cx: &App) -> Div {
    let frame = h_flex()
        .flex_shrink_0()
        .w_full()
        // Kept at its height with no tab open, so the content below does not move.
        .min_h(ui::TAB_HEIGHT)
        .bg(cx.theme().tab_bar);
    if crate::theme::is_pixel(cx) {
        frame.relative().child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(ui::border_width(cx))
                .bg(cx.theme().border),
        )
    } else {
        frame.border_b_1().border_color(cx.theme().border)
    }
}

#[cfg(test)]
impl MainWindow {
    /// The tab strip as drawn, for reading its style.
    pub(crate) fn tab_strip_for_test(&self, cx: &mut Context<Self>) -> Div {
        self.render_tab_strip(cx)
    }

    /// The status bar as drawn, for reading its style.
    pub(crate) fn status_bar_for_test(&self, cx: &mut Context<Self>) -> gpui_kit::Stateful<Div> {
        self.render_status_bar(cx)
    }

    /// The status bar's server item, for reading its style.
    pub(crate) fn status_server_for_test(&self, cx: &App) -> gpui_kit::Stateful<Div> {
        self.server_item(cx)
    }
}

impl MainWindow {
    /// What the window's title bar shows while connected (ADR-032): the connection with its
    /// environment colour, the database picker, then the main window and app commands as icon buttons.
    pub fn title_bar_content(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        // The badges' pixel corners must match the bar they sit on, not the window background.
        let title_bar = cx.theme().title_bar;
        let c = self.conns.read(cx);
        let (profile, info) = (c.profile.clone(), c.session.info().clone());
        // Without a server there is nothing that could be written to.
        let runs = c.runs_statements();
        let env = env_color(profile.color, cx);
        h_flex()
            .size_full()
            .gap(ui::space::SM)
            .child(
                h_flex()
                    .gap(ui::space::SM)
                    .child(
                        div()
                            .size(px(8.))
                            .rounded_full()
                            .bg(env.unwrap_or(crate::theme::edge(muted, 0.5, cx))),
                    )
                    .child(
                        Label::new(profile.name.clone())
                            .text_size(ui::text::MD)
                            .font_semibold(),
                    )
                    .children(env.map(|c| ui::badge_on(env_label(profile.color), c, title_bar, cx)))
                    .children((info.read_only && runs).then(|| {
                        ui::badge_on(
                            t!("main-window-read-only"),
                            cx.theme().warning,
                            title_bar,
                            cx,
                        )
                        .debug_selector(|| "title-read-only".into())
                    })),
            )
            .child(Icon::new(IconName::ChevronRight).size_3().text_color(muted))
            .child(
                div()
                    .w(px(200.))
                    .child(Select::new(&self.db_select).small()),
            )
            .child(ui::spacer())
            .children(self.run_configuration_button(window, cx))
            .child(
                ui::action_button(
                    "tb-search",
                    IconName::Search,
                    t!("main-window-search-everywhere"),
                    &SearchEverywhere,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_search(PaletteTab::All, window, cx);
                })),
            )
            .child(
                ui::action_button(
                    "tb-new-query",
                    IconName::SquarePlus,
                    t!("main-window-new-query"),
                    &NewQueryTab,
                )
                .on_click(
                    cx.listener(|this, _, window, cx| this.new_default_query_tab(window, cx)),
                ),
            )
            .child(ui::separator(cx))
            .child(app_buttons(cx))
            .child(ui::separator(cx))
            .child(
                ui::action_button(
                    "tb-disconnect",
                    IconName::Unplug,
                    t!("main-window-disconnect"),
                    &Disconnect,
                )
                .debug_selector(|| "title-disconnect".into())
                // Red so it does not read as one of the harmless view buttons beside it.
                .with_variant(ui::destructive(cx))
                .on_click(cx.listener(|this, _, window, cx| this.disconnect(window, cx))),
            )
            .into_any_element()
    }

    fn tab_icon(tab: &MainTab) -> IconName {
        match &tab.view {
            TabView::Table(r, _) => match r.kind {
                saveslot_core::RelationKind::View => IconName::Eye,
                saveslot_core::RelationKind::MaterializedView => IconName::Layers,
                _ => IconName::Table,
            },
            TabView::Query(_) => IconName::SquareTerminal,
            TabView::Source(_) => IconName::FileCode,
            TabView::Deps(_) => IconName::Network,
            TabView::Jobs(_) => IconName::Clock,
            TabView::Admin(_) => IconName::Activity,
            TabView::Template(_) => IconName::FileCode,
            TabView::Routine(_) => IconName::FileCode,
            TabView::Generate(_) => IconName::FileCode,
            TabView::Compare(_) => IconName::GitCompare,
            TabView::Diagram(_) => IconName::Network,
            TabView::Problems(_) => IconName::TriangleAlert,
            TabView::Recording(_) => IconName::Play,
        }
    }

    fn render_tab_strip(&self, cx: &mut Context<Self>) -> Div {
        let pixel = crate::theme::is_pixel(cx);
        let bw = ui::border_width(cx);
        let theme = cx.theme();
        let (muted, border, fg, bg, chrome, primary, warning, hover) = (
            theme.muted_foreground,
            theme.border,
            theme.foreground,
            theme.background,
            theme.tab_bar,
            theme.primary,
            theme.warning,
            theme.list_hover,
        );
        // Select on click, close with × or middle click; scrolls horizontally on overflow.
        let tabs: Vec<_> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(ix, t)| {
                let active = self.active == Some(ix);
                let modified = t.dirty
                    || t.query_view().is_some_and(|q| {
                        let q = q.read(cx);
                        q.tx_open() || q.file().is_some_and(|f| f.state() != FileState::Clean)
                    });
                let group: SharedString = format!("tab-{}", t.id).into();
                let close = div()
                    .when(!active, |d| {
                        d.invisible().group_hover(group.clone(), |s| s.visible())
                    })
                    .child(
                        Button::new(("close-tab", t.id))
                            .xsmall()
                            .icon(IconName::X)
                            .accessibility_label(t!(
                                "main-window-close-named",
                                name = t.title.to_string()
                            ))
                            .tooltip_with_action(
                                t!("main-window-close-tab"),
                                &CloseTab,
                                context_of(&CloseTab),
                            )
                            .with_variant(crate::ui::destructive(cx))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.request_close_tab(ix, window, cx)
                            })),
                    );
                let tab = h_flex()
                    .id(("tab", t.id))
                    .group(group)
                    .gap(ui::space::SM)
                    .pl(ui::space::MD)
                    .pr(ui::space::XS)
                    .h(if pixel && !active {
                        ui::TAB_HEIGHT - bw
                    } else {
                        ui::TAB_HEIGHT
                    })
                    .max_w(px(260.))
                    .flex_shrink_0()
                    .when(!pixel, |el| el.border_r_1().border_color(border))
                    .relative()
                    .cursor_pointer()
                    .map(|el| match (active, pixel) {
                        // A box on top and sides in the content colour, notched against the chrome
                        // at the top corners only: its bottom joins the content below.
                        (true, true) => el
                            .bg(bg)
                            .text_color(fg)
                            .border_t(bw)
                            .border_l(bw)
                            .border_r(bw)
                            .border_color(border),
                        // The active tab joins the content below and carries an accent line.
                        (true, false) => el.bg(bg).text_color(fg).child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .right_0()
                                .h(px(2.))
                                .bg(primary),
                        ),
                        (false, _) => el.text_color(muted).hover(|s| s.bg(hover)),
                    })
                    .child(Icon::new(Self::tab_icon(t)).size_3p5())
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_size(ui::text::MD)
                            .child(t.title.clone()),
                    )
                    .children(modified.then(|| {
                        div()
                            .id(("tab-modified", t.id))
                            .size(px(7.))
                            .rounded_full()
                            .bg(warning)
                            .tooltip(|window, cx| {
                                Tooltip::new(t!("main-window-tab-modified")).build(window, cx)
                            })
                    }))
                    .child(close)
                    .on_click(cx.listener(move |this, _, _, cx| this.select_tab(ix, cx)))
                    .on_mouse_up(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| {
                            this.request_close_tab(ix, window, cx)
                        }),
                    );
                if active && pixel {
                    // The box's top corners are notched against the chrome; the wrapper sits in
                    // the strip in the tab's place.
                    ui::notch_top(tab, h_flex().flex_shrink_0(), chrome, cx)
                } else {
                    tab.into_any_element()
                }
            })
            .collect();
        tab_strip_frame(cx).child(
            h_flex()
                .id("tab-strip")
                .flex_1()
                .min_w_0()
                .overflow_x_scroll()
                // The pixel strip's selected tab covers the rule under the row.
                .when(pixel, |el| el.items_start())
                .children(tabs),
        )
    }

    fn render_no_tab(&self, window: &Window, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        ui::empty_state(
            t!("main-window-empty-title"),
            t!("main-window-empty-body"),
            vec![
                Button::new("empty-new-query")
                    .primary()
                    .icon(IconName::SquarePlus)
                    .label(t!("main-window-new-query"))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.new_default_query_tab(window, cx)),
                    )
                    .into_any_element(),
                v_flex()
                    .w_full()
                    .mt(ui::space::MD)
                    .gap(ui::space::XS)
                    .items_center()
                    .child(ui::shortcut_hint(
                        t!("main-window-go-to-object"),
                        &GoToObject,
                        window,
                        cx,
                    ))
                    .child(ui::shortcut_hint(
                        t!("main-window-search-everywhere"),
                        &SearchEverywhere,
                        window,
                        cx,
                    ))
                    .child(ui::shortcut_hint(
                        t!("main-window-new-query"),
                        &NewQueryTab,
                        window,
                        cx,
                    ))
                    .into_any_element(),
            ],
            cx,
        )
        .into_any_element()
    }
}

/// App-wide commands that sit in the title bar on every screen: shortcuts, light/dark, settings.
pub fn app_buttons(cx: &App) -> impl IntoElement + use<> {
    let dark = is_dark(cx);
    h_flex()
        .gap(px(2.))
        .child(
            ui::action_button(
                "tb-shortcuts",
                IconName::Keyboard,
                t!("app-shortcuts"),
                &ShowShortcuts,
            )
            .on_click(|_, window, cx| window.dispatch_action(Box::new(ShowShortcuts), cx)),
        )
        .child(
            ui::action_button(
                "tb-theme",
                if dark { IconName::Sun } else { IconName::Moon },
                if dark {
                    t!("app-light-mode")
                } else {
                    t!("app-dark-mode")
                },
                &ToggleTheme,
            )
            .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleTheme), cx)),
        )
        .child(
            ui::action_button(
                "tb-settings",
                IconName::Settings,
                t!("app-settings"),
                &OpenSettings,
            )
            .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenSettings), cx)),
        )
}

impl Render for MainWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.conns.read(cx);
        let info = c.session.info().clone();
        let profile = c.profile.clone();
        let lost = c.lost;
        let reconnecting = c.reconnecting;
        let reconnect_error = c.reconnect_error.clone();
        let sidebar_w = cx.global::<AppState>().sidebar_width();

        let mut main = v_flex().size_full().child(self.render_tab_strip(cx));
        if lost {
            let danger = cx.theme().danger;
            main = main.child(
                h_flex()
                    .gap(ui::space::SM)
                    .px(ui::space::LG)
                    .py(ui::space::SM)
                    .bg(crate::theme::tint(danger, 0.12, cx))
                    .border_b_1()
                    .border_color(crate::theme::edge(danger, 0.4, cx))
                    .child(if reconnecting {
                        crate::anim::art("reconnecting-art", crate::anim::Art::Connecting, 1)
                            .into_any_element()
                    } else {
                        Icon::new(IconName::TriangleAlert)
                            .text_color(danger)
                            .into_any_element()
                    })
                    .child(Label::new(t!("main-window-connection-lost")).font_semibold())
                    .child(ui::spacer())
                    .children(
                        reconnect_error
                            .map(|e| Label::new(e).text_size(ui::text::SM).text_color(danger)),
                    )
                    .child(
                        Button::new("reconnect")
                            .primary()
                            .small()
                            .icon(IconName::RefreshCw)
                            .label(if reconnecting {
                                t!("services-reconnecting")
                            } else {
                                t!("services-reconnect")
                            })
                            .disabled(reconnecting)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.conns.update(cx, |c, cx| c.reconnect(cx));
                            })),
                    ),
            );
        }
        // An administration tab refreshes itself only while it is the one on screen.
        let active_id = self.active.and_then(|a| self.tabs.get(a)).map(|t| t.id);
        for t in &self.tabs {
            if let TabView::Admin(v) = &t.view {
                let shown = Some(t.id) == active_id;
                if v.read(cx).visible() != shown {
                    v.update(cx, |a, _| a.set_visible(shown));
                }
            }
        }
        let content: gpui_kit::AnyElement = match self.active.and_then(|a| self.tabs.get(a)) {
            Some(t) => match &t.view {
                TabView::Table(_, v) => AnyView::from(v.clone()).into_any_element(),
                TabView::Query(v) => AnyView::from(v.clone()).into_any_element(),
                TabView::Source(v) => AnyView::from(v.clone()).into_any_element(),
                TabView::Deps(v) => AnyView::from(v.clone()).into_any_element(),
                TabView::Jobs(v) => AnyView::from(v.clone()).into_any_element(),
                TabView::Admin(v) => AnyView::from(v.clone()).into_any_element(),
                TabView::Template(v) => AnyView::from(v.clone()).into_any_element(),
                TabView::Routine(v) => AnyView::from(v.clone()).into_any_element(),
                TabView::Generate(v) => AnyView::from(v.clone()).into_any_element(),
                TabView::Compare(v) => AnyView::from(v.clone()).into_any_element(),
                TabView::Diagram(v) => AnyView::from(v.clone()).into_any_element(),
                TabView::Problems(v) => AnyView::from(v.clone()).into_any_element(),
                TabView::Recording(v) => AnyView::from(v.clone()).into_any_element(),
            },
            None => self.render_no_tab(window, cx),
        };
        main = main.child(div().flex_1().min_h_0().child(content));

        let status_bar = self.render_status_bar(cx);
        // Window title: active tab, connection, database.
        let title = format!(
            "{} — {} · {} — SaveSlot",
            self.active
                .and_then(|i| self.tabs.get(i))
                .map_or("No tab open", |t| t.title.as_str()),
            profile.name,
            self.conns.read(cx).database_label(&info.current_database)
        );
        if self.last_title != title {
            window.set_window_title(&title);
            self.last_title = title;
        }

        v_flex()
            .id("main-window")
            .key_context(CTX_MAIN_WINDOW)
            .track_focus(&self.focus)
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .on_action(cx.listener(|this, _: &Disconnect, window, cx| this.disconnect(window, cx)))
            .on_action(
                cx.listener(|this, _: &BackToConnections, window, cx| this.disconnect(window, cx)),
            )
            .on_action(cx.listener(|this, _: &Reconnect, _, cx| {
                if !this.refuse_without_server(cx) {
                    this.conns.update(cx, |c, cx| c.reconnect(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                this.request_close_active_tab(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &EditTemplates, window, cx| this.open_templates(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ShowProblems, window, cx| this.open_problems(window, cx)),
            )
            .on_action(cx.listener(|this, _: &NewQueryTab, window, cx| {
                this.new_default_query_tab(window, cx)
            }))
            .on_action(cx.listener(|this, _: &MoveTabLeft, _, cx| this.move_active_tab(-1, cx)))
            .on_action(cx.listener(|this, _: &MoveTabRight, _, cx| this.move_active_tab(1, cx)))
            .on_action(cx.listener(|this, _: &GoToObject, window, cx| {
                this.open_search(PaletteTab::Objects, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FindAction, window, cx| {
                this.open_search(PaletteTab::Actions, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SearchEverywhere, window, cx| {
                this.open_search(PaletteTab::All, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SearchSources, window, cx| {
                this.open_search(PaletteTab::Sources, window, cx);
            }))
            .on_action(cx.listener(|this, _: &RunLastConfiguration, window, cx| {
                this.run_last_configuration(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ChooseRunConfiguration, window, cx| {
                this.open_search(PaletteTab::Configurations, window, cx);
            }))
            .on_action(cx.listener(|this, _: &RunExternalTool, window, cx| {
                this.open_search(PaletteTab::Tools, window, cx);
            }))
            .on_action(cx.listener(|this, _: &RecordRun, window, cx| this.record_run(window, cx)))
            .on_action(cx.listener(|this, _: &SaveAsRunConfiguration, window, cx| {
                this.save_as_configuration(window, cx);
            }))
            .on_action(cx.listener(|_, _: &EditRunConfigurations, window, cx| {
                run_config::edit(Start::List, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NavigateBack, _, cx| this.navigate(true, cx)))
            .on_action(cx.listener(|this, _: &NavigateForward, _, cx| this.navigate(false, cx)))
            .capture_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, _, _| {
                this.shift_click = ev.modifiers == Modifiers::shift();
            }))
            .child(self.watch_shift_scrolls(cx))
            .on_action(cx.listener(|this, _: &FocusSidebarFilter, window, cx| {
                this.show_side(false, window, cx);
                this.sidebar.update(cx, |s, cx| s.focus_filter(window, cx));
            }))
            .on_action(cx.listener(|this, _: &GoToFile, window, cx| {
                this.open_search(PaletteTab::Files, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowBookmarks, window, cx| {
                this.show_bookmarks(window, cx);
            }))
            .on_action(cx.listener(|this, _: &GoToSymbol, window, cx| {
                this.open_search(PaletteTab::Symbols, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleFiles, window, cx| {
                this.show_side(!this.show_files, window, cx)
            }))
            .child(
                div().flex_1().min_h_0().child(
                    h_resizable("main-window-split")
                        .with_state(&self.panel_state)
                        .child(
                            resizable_panel()
                                .size(px(sidebar_w))
                                .child(self.render_side(cx)),
                        )
                        .child(resizable_panel().child(main)),
                ),
            )
            .child(status_bar)
    }
}

fn relation_noun(t: &RelationRef) -> &'static str {
    match t.kind {
        saveslot_core::RelationKind::Table => "Table",
        saveslot_core::RelationKind::View => "View",
        saveslot_core::RelationKind::MaterializedView => "Materialized view",
        _ => "Relation",
    }
}

fn hash_text(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// Ask before unapplied edits in query results are lost; `discard_and_continue` runs on OK, once
/// this dialog is closed. The dialog closes the topmost one after its button, so a question asked
/// by `discard_and_continue` must not be open before that.
pub fn guard_result_changes(
    window: &mut Window,
    cx: &mut gpui_kit::App,
    count: usize,
    discard_and_continue: impl Fn(&mut Window, &mut gpui_kit::App) + 'static,
) {
    let proceed = std::rc::Rc::new(discard_and_continue);
    window.open_alert_dialog(cx, move |alert, _, _| {
        let proceed = proceed.clone();
        alert
            .title(t!("result-edit-discard-title"))
            .description(t!("result-edit-discard-description", count = count))
            .ok_text(t!("result-edit-discard-ok"))
            .ok_variant(gpui_kit::component::button::ButtonVariant::Danger)
            .show_cancel(true)
            .on_ok(move |_, window, cx| {
                let proceed = proceed.clone();
                window.defer(cx, move |window, cx| proceed(window, cx));
                true
            })
    });
}
