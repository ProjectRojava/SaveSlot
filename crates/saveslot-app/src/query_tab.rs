//! SQL query tab: editor, run/cancel, per-statement results, messages, transactions and history.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::base::input::{
    Diagnostic, DiagnosticSeverity, LineDecoration, LineDecorationCollection,
    LineDecorationProvider,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{
    Editor, EditorState, Input, InputEvent, InputState, RopeExt as _,
};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::table::{DataTable, TableEvent, TableState};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{
    Disableable as _, Icon, IndexPath, ResizablePanelEvent, ResizableState, Selectable as _,
    Sizable as _, WindowExt as _, h_flex, resizable_panel, v_flex, v_resizable,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, ClickEvent, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    Focusable, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, UniformListScrollHandle,
    Window, div, px, uniform_list,
};
use saveslot_core::keymap::Area;
use saveslot_core::sql::{
    TokenKind, error_offset_in_document, is_ddl_keyword, split, split_dialect,
    statement_at_dialect, tokenize,
};
use saveslot_core::{
    DbError, ExecOptions, ExecResult, GuardAction, GuardClass, GuardRules, Isolation, Notice,
    ResultSet, Savepoints, StatementOutcome, TxMode, TxStatus, TypeClass, format_unix_utc,
};
use saveslot_lang::BoundStatement;
use saveslot_pg::SessionHandle;
use saveslot_store::HistoryEntry;
use saveslot_transfer::{ExportFormat, ExportOptions};

use crate::actions::*;
use crate::chart::ChartView;
use crate::geo::GeoView;
use crate::grid::{
    AggregatePanel, AltView, GridView, ResultSetDelegate, error_text, view_switcher,
};
use crate::i18n::t;
use crate::inspector::Inspector;
use crate::keymap::{CTX_DATA_GRID, CTX_SQL_EDITOR, context_of, shown};
use crate::notify::{Notice as UiNotice, Severity, notify};
use crate::profile_connections::{DatabaseChoice, ProfileConnections};
use crate::state::AppState;
use crate::ui;
use saveslot_core::timing::ActionTag;

mod compare;
mod configured;
mod file;
pub use file::FileState;
pub(crate) use file::leads_out;
pub(crate) mod editing;
mod git;
mod history;
pub(crate) mod language;
mod marks;
mod output;
mod params;
mod plan;
#[cfg(test)]
pub(crate) use plan::PlanMode;
mod result_edit;

#[cfg(test)]
pub use result_edit::EditStatus;
mod schema;
pub use params::ParamEntry;
pub(crate) use params::patterns_for;

/// Paints a subtle band behind the rows of the statement under the cursor.
struct StatementBand {
    rows: Rc<Cell<Option<(usize, usize)>>>,
}

impl LineDecorationProvider for StatementBand {
    fn line_decorations(&self, rows: Range<usize>, cx: &gpui_kit::App) -> Vec<LineDecoration> {
        let Some((first, last)) = self.rows.get() else {
            return Vec::new();
        };
        let color = cx.theme().accent.opacity(0.10);
        (first..=last)
            .filter(|r| rows.contains(r))
            .map(|r| LineDecoration::new(r).with_background(color))
            .collect()
    }
}

pub const MAX_ROWS_CHOICES: [usize; 5] = [100, 500, 1_000, 5_000, 10_000];

pub enum QueryEvent {
    /// Go to a table or view of the model (Go to declaration): open it and show it in the explorer.
    OpenObject(crate::sidebar::ObjectRef),
    /// A DDL statement succeeded: the schema cache of `database` is stale. `schemas` names the
    /// ones it touched; `None` when that cannot be told (the whole database is then stale).
    DdlExecuted {
        database: String,
        schemas: Option<Vec<String>>,
    },
    /// A code action asks for the table form (Create table, Create column).
    OpenTableDialog(crate::table_dialog::TableTarget),
    /// Open `sql` in a new query tab (double-click in the history).
    OpenInNewTab { database: String, sql: String },
    /// The tab's file was written.
    FileSaved(std::path::PathBuf),
    /// The tab became a file (*Save as*).
    FileBound,
    /// The toolbar's *Local history*.
    ShowHistory,
    /// The `COMMIT` of *Commit and close* succeeded: the tab with this id can go.
    CommittedForClose(u64),
    /// Connect to the data source a file is mapped to, and open it there.
    SwitchSource {
        profile: uuid::Uuid,
        path: std::path::PathBuf,
    },
}

impl EventEmitter<QueryEvent> for QueryTab {}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RunScope {
    Statement,
    All,
}

pub enum ResultBody {
    Rows {
        table: Entity<TableState<ResultSetDelegate>>,
        /// Figures for the selected range (Phase 12f), one panel per result.
        aggregates: Entity<AggregatePanel>,
        rows: usize,
        truncated: bool,
        /// The statement that produced it, so an export can re-run it without a row limit.
        sql: String,
        /// Whether its rows can be edited (Phase 12j).
        edit: result_edit::EditStatus,
        /// Its chart (Phase 12l), made when first shown; kept, with its settings, while the
        /// result is (a pinned result keeps it across runs).
        chart: Option<Entity<ChartView>>,
        /// The chart is shown instead of the grid.
        show_chart: bool,
        /// Whether it has a geometry column or numeric columns to map (Phase 12m).
        mappable: bool,
        /// Its map, made when first shown; kept like the chart.
        geo: Option<Entity<GeoView>>,
        /// The map is shown beside the grid.
        show_geo: bool,
    },
    Command {
        tag: String,
        rows_affected: u64,
        /// From a run that was rolled back at the end: the rows were not changed.
        rolled_back: bool,
    },
    Error {
        error: Box<DbError>,
        stmt_start: usize,
    },
    /// A comparison of two row results (Phase 12k).
    Diff {
        view: Entity<crate::diff_view::DiffView>,
    },
}

impl ResultTab {
    #[cfg(test)]
    pub fn body_is_error(&self) -> bool {
        matches!(self.body, ResultBody::Error { .. })
    }

    #[cfg(test)]
    pub fn error_parts(&self) -> Option<(DbError, usize)> {
        match &self.body {
            ResultBody::Error { error, stmt_start } => Some(((**error).clone(), *stmt_start)),
            _ => None,
        }
    }
}

pub struct ResultTab {
    pub title: SharedString,
    /// A pinned tab survives the next run (which opens its results beside it).
    pub pinned: bool,
    pub body: ResultBody,
    pub elapsed: Duration,
}

#[derive(Clone)]
pub struct Message {
    pub text: SharedString,
    pub error: bool,
    /// `HH:MM:SS` (UTC) when it happened.
    pub time: SharedString,
    /// Where in the script it came from: clicking the entry goes there.
    pub source: Option<Source>,
}

/// The statement an Output entry is about and, for an error, the error (its position is mapped
/// into the script).
#[derive(Clone)]
pub struct Source {
    pub stmt_start: usize,
    pub error: Option<DbError>,
}

/// The statements of `text`, which starts at `offset` in the editor. They are framed as the server
/// reads them (MySQL: its quotes, comments and `DELIMITER`), and a client `DELIMITER x` line is
/// never sent.
pub(crate) fn statements_in(
    text: &str,
    offset: usize,
    dialect: saveslot_core::script::SqlDialect,
) -> Vec<(String, usize)> {
    split_dialect(text, dialect)
        .iter()
        .filter(|s| s.delimiter.is_none())
        .map(|s| (s.text(text).to_owned(), offset + s.byte_range.start))
        .collect()
}

fn clock() -> SharedString {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
        % 86_400;
    format!(
        "{:02}:{:02}:{:02}",
        secs / 3_600,
        secs % 3_600 / 60,
        secs % 60
    )
    .into()
}

/// A risky statement the user is asked about.
#[derive(Debug, Clone, PartialEq)]
pub struct GuardFinding {
    /// 1-based position in the script.
    pub number: usize,
    pub sql: String,
    pub class: GuardClass,
    /// A guard rule asks about this statement's class.
    pub by_rule: bool,
    /// The server will commit the open transaction when it runs (MySQL, MariaDB).
    pub commits_open_transaction: bool,
}

impl GuardFinding {
    /// What the dialog says the statement does.
    pub fn describe(&self) -> String {
        match (self.by_rule, self.commits_open_transaction) {
            (true, true) => format!("{} and commits the open transaction", self.class.describe()),
            (false, true) => "commits the open transaction".to_owned(),
            _ => self.class.describe().to_owned(),
        }
    }
}

/// A script held back by the guard rails until the user answers.
pub struct PendingGuard {
    statements: Vec<(String, usize)>,
    bound: Vec<Option<BoundStatement>>,
    pub findings: Vec<GuardFinding>,
    /// A dry run needs no open transaction and no transaction control in the script.
    pub can_dry_run: bool,
}

enum Gate {
    Go,
    Ask(PendingGuard),
    Refuse(String),
}

struct RunState {
    total: usize,
    current: usize,
    started: Instant,
    cancelling: bool,
}

pub struct QueryTab {
    /// Set when the tab is a file rather than a console.
    file: Option<file::FileBinding>,
    /// A mapped schema the console's session has not been told yet.
    schema_unset: bool,
    /// The schema of the run configuration run last, until the user chooses another. It comes
    /// before the file's own.
    configured_schema: Option<String>,
    /// The parameter values of the run that is starting.
    given: Option<configured::Given>,
    /// Typed in since the last history snapshot, and when that was.
    edited: bool,
    edit_seen: SharedString,
    marks: marks::Marks,
    git: git::GitMarks,
    last_snapshot: Instant,
    conns: Entity<ProfileConnections>,
    tab_id: u64,
    pub database: String,
    pub editor: Entity<EditorState>,
    session: Option<SessionHandle>,
    pub results: Vec<ResultTab>,
    /// `None` shows the Messages tab.
    pub active: Option<usize>,
    pub messages: Vec<Message>,
    run: Option<RunState>,
    run_task: Option<Task<()>>,
    /// The action of the run or result apply in flight: the editability checks that follow
    /// it are its steps too, and take it (ADR-080).
    check_action: Option<ActionTag>,
    tick_task: Option<Task<()>>,
    pub tx: TxStatus,
    /// When SaveSlot opens a transaction for the user (TX-1).
    pub tx_mode: TxMode,
    pub isolation: Isolation,
    /// Savepoints of the open transaction.
    pub savepoints: Savepoints,
    tx_opened: Option<Instant>,
    tx_statements: usize,
    /// Set while *Commit and close* runs; true once the server has confirmed the `COMMIT`.
    commit_then_close: Option<bool>,
    tx_idle_warned: bool,
    tx_tick: Option<Task<()>>,
    pub max_rows: usize,
    pub stop_on_error: bool,
    pub show_history: bool,
    /// Held back by the guard rails (ADR-026) until the user confirms.
    pending_guard: Option<PendingGuard>,
    /// Waiting for values for the script's query parameters (ADR-029).
    pending_params: Option<params::PendingParams>,
    language: language::Language,
    /// What the lower panel shows while no result tab is selected.
    pub panel: editing::Panel,
    plan: Option<plan::PlanState>,
    last_plans: plan::LastPlans,
    explaining: bool,
    explain_task: Option<Task<()>>,
    /// The result tab being renamed, and its input.
    renaming: Option<(usize, Entity<InputState>)>,
    /// The schema chosen for this console (`SET search_path`, `USE`), if any.
    pub schema: Option<String>,
    schema_select: Entity<SelectState<Vec<String>>>,
    /// What the schema selector currently lists.
    schema_names: Vec<String>,
    /// Last values entered here, by parameter name; secret-looking names are never kept.
    param_last: std::collections::BTreeMap<String, Option<String>>,
    /// The console's draft slot: what its remembered parameter values are filed under.
    pub param_slot: Option<i64>,
    /// The running script executes inside a transaction that is always rolled back.
    dry_run: bool,
    /// A `SET search_path` or `USE` ran: unqualified DDL targets are no longer in the default schema.
    search_path_changed: bool,
    history_query: Entity<InputState>,
    history_this_profile: bool,
    /// `None` shows every outcome; otherwise `ok`, `error` or `cancelled`.
    history_outcome: Option<&'static str>,
    history_scroll: UniformListScrollHandle,
    db_select: Entity<SelectState<Vec<DatabaseChoice>>>,
    split_state: Entity<ResizableState>,
    selected_cell: Option<(usize, usize, usize)>,
    /// The open quick filter bar: result tab, bar and its subscription. Its conditions are
    /// evaluated locally on the fetched rows.
    quick: Option<(usize, Entity<crate::grid::QuickFilterBar>, Subscription)>,
    /// Another view of a result (Phase 12f), keyed by the result's grid (indices shift when
    /// results are closed or run again), with its snapshot.
    alt: Option<(gpui_kit::EntityId, Entity<AltView>)>,
    /// Rows (first, last) of the statement under the cursor, shared with the editor's decoration.
    current_rows: Rc<Cell<Option<(usize, usize)>>>,
    _band: LineDecorationCollection,
    highlight_task: Option<Task<()>>,
    /// Checks whether finished results can be edited (Phase 12j).
    edit_check_task: Option<Task<()>>,
    /// Applies a result's edits, then runs its query again.
    edit_apply_task: Option<Task<()>>,
    /// "Changes applied" beside the result's edit line: its number, so each apply replays the
    /// animation, and the timer that takes it away.
    edit_saved: Option<usize>,
    edit_saved_count: usize,
    edit_saved_clear: Option<Task<()>>,
    review_sub: Option<Subscription>,
    /// Computes a comparison of two results (Phase 12k).
    compare_task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl QueryTab {
    pub fn new(
        conns: Entity<ProfileConnections>,
        tab_id: u64,
        database: String,
        initial_sql: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let production = conns.read(cx).profile.color == saveslot_core::EnvTag::Prod;
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("sql")
                .line_number(true)
        });
        if let Some(sql) = initial_sql {
            editor.update(cx, |e, cx| e.set_value(sql, window, cx));
        }
        let history_query = cx.new(|cx| InputState::new(window, cx).placeholder("Search history"));
        let db_names = {
            let c = conns.read(cx);
            let mut names: Vec<DatabaseChoice> = c
                .cache
                .databases
                .data()
                .map(|d| d.iter().map(|d| c.database_choice(&d.name)).collect())
                .unwrap_or_default();
            if !names.iter().any(|n| n.name == database) {
                names.insert(0, c.database_choice(&database));
            }
            names
        };
        let ix = db_names
            .iter()
            .position(|n| n.name == database)
            .map(IndexPath::new);
        let db_select = cx.new(|cx| SelectState::new(db_names, ix, window, cx));
        let schema_select = cx.new(|cx| SelectState::new(Vec::new(), None, window, cx));
        let split_state = cx.new(|_| ResizableState::default());
        let mut subs = vec![
            cx.subscribe_in(
                &schema_select,
                window,
                |this, _, ev: &SelectEvent<Vec<String>>, window, cx| {
                    if let SelectEvent::Confirm(Some(schema)) = ev {
                        this.set_schema(schema.clone(), window, cx);
                    }
                },
            ),
            cx.subscribe(&history_query, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(
                &db_select,
                window,
                |this, _, ev: &SelectEvent<Vec<DatabaseChoice>>, window, cx| {
                    if let SelectEvent::Confirm(Some(db)) = ev {
                        this.rebind(db.clone(), window, cx);
                    }
                },
            ),
            cx.subscribe(&split_state, |_, state, _: &ResizablePanelEvent, cx| {
                let sizes = state.read(cx).sizes().clone();
                if let [top, bottom] = sizes.as_slice() {
                    let (t, b): (f32, f32) = ((*top).into(), (*bottom).into());
                    if t + b > 1.0 {
                        cx.global_mut::<AppState>().settings.state.query_split = Some(t / (t + b));
                    }
                }
            }),
        ];
        // Typing removes the error underline; moving the cursor does not.
        subs.push(cx.subscribe(&editor, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                this.clear_error_decoration(cx);
                this.language.selection_stack.clear();
                this.schedule_analysis(cx);
            }
        }));
        // Current-statement highlight, recomputed (debounced) after edits and cursor moves.
        subs.push(cx.observe(&editor, |this, _, cx| {
            this.schedule_highlight(cx);
            this.sync_file_dirty(cx);
            this.note_edit(cx);
            this.follow_marks(cx);
            this.follow_head(cx);
        }));
        if let Some(workspace) = crate::workspace_state::current(cx) {
            subs.push(cx.observe_in(&workspace, window, |this, _, window, cx| {
                this.apply_mapping(window, cx);
                this.follow_git_status(cx);
            }));
        }
        // A file is looked at again when its tab is used.
        let editor_focus = editor.focus_handle(cx);
        subs.push(cx.on_focus_in(&editor_focus, window, |this, window, cx| {
            this.check_disk(window, cx)
        }));
        subs.push(cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.check_disk(window, cx);
            }
        }));
        let current_rows = Rc::new(Cell::new(None));
        let band = editor.update(cx, |e, cx| {
            e.create_line_decorations_collection(
                Rc::new(StatementBand {
                    rows: current_rows.clone(),
                }),
                cx,
            )
        });
        let language = {
            let info = conns.read(cx).session.info();
            let engine = info.engine;
            let dialect = info.sql_dialect();
            let server_version = saveslot_lang::parse_server_version(&info.server_version);
            let config_dir = cx.global::<AppState>().store.config_dir.clone();
            language::Language::new(
                engine,
                dialect,
                Self::language_patterns(dialect, cx),
                production,
                language::ServerFacts {
                    version: server_version,
                    name_rules: info
                        .mysql
                        .as_ref()
                        .map(|my| saveslot_core::NameRules::new(my, &info.current_database)),
                    sql_mode: info.mysql.as_ref().map(|my| my.sql_mode.clone()),
                },
                config_dir,
            )
        };
        let mut this = Self {
            file: None,
            schema_unset: false,
            configured_schema: None,
            given: None,
            edited: false,
            edit_seen: editor.read(cx).value(),
            marks: marks::Marks::default(),
            git: git::GitMarks::default(),
            last_snapshot: cx.background_executor().now(),
            conns,
            tab_id,
            database,
            editor,
            session: None,
            results: Vec::new(),
            active: None,
            messages: Vec::new(),
            run: None,
            run_task: None,
            check_action: None,
            tick_task: None,
            tx: TxStatus::Idle,
            tx_mode: TxMode::default_for(production),
            isolation: Isolation::Default,
            savepoints: Savepoints::default(),
            pending_guard: None,
            pending_params: None,
            language,
            panel: editing::Panel::default(),
            plan: None,
            last_plans: Default::default(),
            explaining: false,
            explain_task: None,
            renaming: None,
            schema: None,
            schema_select,
            schema_names: Vec::new(),
            param_last: Default::default(),
            param_slot: None,
            dry_run: false,
            search_path_changed: false,
            tx_opened: None,
            tx_statements: 0,
            commit_then_close: None,
            tx_idle_warned: false,
            tx_tick: None,
            max_rows: cx.global::<AppState>().settings.user.data.max_result_rows,
            stop_on_error: true,
            show_history: false,
            history_query,
            history_this_profile: false,
            history_outcome: None,
            history_scroll: UniformListScrollHandle::new(),
            db_select,
            split_state,
            selected_cell: None,
            quick: None,
            alt: None,
            current_rows,
            _band: band,
            highlight_task: None,
            edit_check_task: None,
            edit_apply_task: None,
            edit_saved: None,
            edit_saved_count: 0,
            edit_saved_clear: None,
            review_sub: None,
            compare_task: None,
            _subs: subs,
        };
        this.install_language(cx);
        let watched = this.conns.clone();
        this._subs
            .push(cx.observe_in(&watched, window, |this, _, window, cx| {
                this.language_model_changed(cx);
                this.refresh_schema_items(window, cx);
            }));
        this.refresh_schema_items(window, cx);
        let ready = if !this.conns.read(cx).runs_statements() {
            t!("ddl-folder-ready")
        } else {
            let mut text = t!("query-ready");
            if let Some(keys) = shown("RunStatement", Area::SqlEditor, cx) {
                text = format!("{text} {}", t!("query-ready-statement", keys = keys));
            }
            if let Some(keys) = shown("RunAll", Area::SqlEditor, cx) {
                text = format!("{text} {}", t!("query-ready-all", keys = keys));
            }
            text
        };
        this.log(false, ready);
        this
    }

    fn schedule_highlight(&mut self, cx: &mut Context<Self>) {
        self.highlight_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(50))
                .await;
            this.update(cx, |t, cx| t.update_highlight(cx)).ok();
        }));
    }

    /// Recompute the statement under the cursor and its rows.
    pub fn update_highlight(&mut self, cx: &mut Context<Self>) {
        let (text, cursor) = {
            let e = self.editor.read(cx);
            (e.value().to_string(), e.cursor())
        };
        let dialect = self.conns.read(cx).session.info().sql_dialect();
        let rows = statement_at_dialect(&text, cursor, dialect).map(|s| {
            let first = saveslot_core::sql::byte_to_line_col(&text, s.byte_range.start).0;
            let last = saveslot_core::sql::byte_to_line_col(&text, s.byte_range.end).0;
            (first, last)
        });
        if rows != self.current_rows.get() {
            self.current_rows.set(rows);
            self.editor.update(cx, |_, cx| cx.notify());
        }
        self.update_caret_state(cx);
    }

    #[cfg(test)]
    pub fn current_statement_rows(&self) -> Option<(usize, usize)> {
        self.current_rows.get()
    }

    #[cfg(test)]
    pub fn use_session_for_test(&mut self, s: SessionHandle) {
        self.session = Some(s);
    }

    #[cfg(test)]
    pub fn set_text_for_test(
        &mut self,
        text: &str,
        cursor_byte: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let t = text.to_owned();
        self.editor.update(cx, |e, cx| {
            e.set_value(t, window, cx);
            let pos = e.text().offset_to_position(cursor_byte.min(text.len()));
            e.set_cursor_position(pos, window, cx);
        });
        // Programmatic edits raise no `Change`; typing does.
        self.schedule_analysis(cx);
    }

    /// Replace the whole text (a rename rewrote the script) and analyse it again.
    pub fn replace_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |e, cx| e.set_value(text, window, cx));
        self.schedule_analysis(cx);
        cx.notify();
    }

    #[cfg(test)]
    pub fn selected_range_for_test(&self, cx: &gpui_kit::App) -> std::ops::Range<usize> {
        self.editor.read(cx).selected_range()
    }

    #[cfg(test)]
    pub fn expand_template_for_test(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.expand_template(window, cx)
    }

    pub fn text(&self, cx: &gpui_kit::App) -> String {
        self.editor.read(cx).value().to_string()
    }

    /// 1-based index of the statement being executed (0 when idle).
    #[cfg(test)]
    pub fn current_statement(&self) -> usize {
        self.run.as_ref().map_or(0, |r| r.current)
    }

    #[cfg(test)]
    pub fn tab_id_for_test(&self) -> u64 {
        self.tab_id
    }

    pub fn is_running(&self) -> bool {
        self.run.is_some()
    }

    pub fn tx_open(&self) -> bool {
        self.tx.is_open()
    }

    /// The lines of **Output**.
    #[cfg(test)]
    pub(crate) fn said_for_test(&self) -> Vec<SharedString> {
        self.messages.iter().map(|m| m.text.clone()).collect()
    }

    fn log(&mut self, error: bool, text: impl Into<SharedString>) {
        self.log_at(error, text, None);
    }

    fn log_at(&mut self, error: bool, text: impl Into<SharedString>, source: Option<Source>) {
        self.messages.push(Message {
            text: text.into(),
            error,
            time: clock(),
            source,
        });
        if self.messages.len() > 2_000 {
            self.messages.drain(..500);
        }
    }

    // ---- running -----------------------------------------------------------------------------

    /// The statements to run for `scope`: `(text, byte offset in the editor)`. A selection wins.
    pub fn statements_for(&self, scope: RunScope, cx: &gpui_kit::App) -> Vec<(String, usize)> {
        let ed = self.editor.read(cx);
        let text = ed.value().to_string();
        let sel = ed.selected_range();
        let dialect = self.conns.read(cx).session.info().sql_dialect();
        if !sel.is_empty()
            && sel.end <= text.len()
            && text.is_char_boundary(sel.start)
            && text.is_char_boundary(sel.end)
        {
            return statements_in(&text[sel.clone()], sel.start, dialect);
        }
        match scope {
            RunScope::All => self.all_statements(cx),
            RunScope::Statement => statement_at_dialect(&text, ed.cursor(), dialect)
                .filter(|s| s.delimiter.is_none())
                .map(|s| vec![(s.text(&text).to_owned(), s.byte_range.start)])
                .unwrap_or_default(),
        }
    }

    /// The whole script, whatever is selected.
    fn all_statements(&self, cx: &gpui_kit::App) -> Vec<(String, usize)> {
        let dialect = self.conns.read(cx).session.info().sql_dialect();
        statements_in(&self.text(cx), 0, dialect)
    }

    pub fn run(&mut self, scope: RunScope, window: &mut Window, cx: &mut Context<Self>) {
        if self.run.is_some() || self.refuse_without_server(window, cx) {
            return;
        }
        let statements = self.statements_for(scope, cx);
        if statements.is_empty() {
            notify(
                window,
                cx,
                UiNotice::new(Severity::Info, "Nothing to run", "Type a statement first."),
            );
            return;
        }
        self.run_statements(statements, window, cx);
    }

    /// Run `statements` after the guard rails have looked at them (ADR-026): read-only profiles
    /// and `block` rules refuse before anything is sent, `confirm` rules ask first.
    pub fn run_statements(
        &mut self,
        statements: Vec<(String, usize)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.begin_run(statements, false, window, cx);
    }

    /// Run inside a transaction that is rolled back, and report what each statement did.
    pub fn dry_run(&mut self, scope: RunScope, window: &mut Window, cx: &mut Context<Self>) {
        if self.run.is_some() || self.refuse_without_server(window, cx) {
            return;
        }
        let statements = self.statements_for(scope, cx);
        if statements.is_empty() {
            notify(
                window,
                cx,
                UiNotice::new(Severity::Info, "Nothing to run", "Type a statement first."),
            );
            return;
        }
        self.begin_run(statements, true, window, cx);
    }

    fn guarded_run(
        &mut self,
        statements: Vec<(String, usize)>,
        bound: Vec<Option<BoundStatement>>,
        dry_run: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.run.is_some() || statements.is_empty() {
            return;
        }
        self.pending_guard = None;
        match self.gate(statements, &bound, dry_run, cx) {
            (Gate::Go, statements) => self.start_run(statements, bound, dry_run, window, cx),
            (Gate::Refuse(why), _) => self.refuse(why, window, cx),
            (Gate::Ask(pending), _) => {
                self.pending_guard = Some(pending);
                crate::guard_dialog::open(cx.entity(), window, cx);
                cx.notify();
            }
        }
    }

    /// Decide, before anything runs, what the guard rails say about the whole script.
    fn gate(
        &self,
        statements: Vec<(String, usize)>,
        bound: &[Option<BoundStatement>],
        dry_run: bool,
        cx: &gpui_kit::App,
    ) -> (Gate, Vec<(String, usize)>) {
        let conns = self.conns.read(cx);
        let profile = &conns.profile;
        let dialect = conns.session.info().sql_dialect();
        let rules = GuardRules::from_settings(&cx.global::<AppState>().settings.user.guard);
        let tag = crate::theme::env_label(profile.color);
        let mut findings: Vec<GuardFinding> = Vec::new();
        let mut controls_tx = false;
        let tx_open = self
            .session
            .as_ref()
            .map_or(self.tx.is_open(), |s| s.tx_status().is_open());
        // MySQL and MariaDB commit by themselves on DDL and a few other statements: say so before
        // the statement takes the user's pending work with it.
        let auto_commits = conns
            .session
            .info()
            .capabilities
            .contains(saveslot_core::Capabilities::IMPLICIT_COMMIT_DDL);
        let sent: Vec<&str> = statements
            .iter()
            .enumerate()
            .map(|(i, (original, _))| {
                bound
                    .get(i)
                    .and_then(Option::as_ref)
                    .map_or(original.as_str(), |b| b.sql.as_str())
            })
            .collect();
        let commits_work = if auto_commits {
            saveslot_core::commits_open_work(&sent, self.tx_mode, tx_open)
        } else {
            Vec::new()
        };
        let commits_on_own =
            auto_commits && sent.iter().any(|s| saveslot_core::commits_implicitly(s));
        for (i, (original, _)) in statements.iter().enumerate() {
            let number = i + 1;
            // The guard rails judge what will be sent, with `${var}` text already pasted in.
            let sql = bound
                .get(i)
                .and_then(Option::as_ref)
                .map_or(original, |b| &b.sql);
            let g = saveslot_lang::guard_statement(sql, dialect);
            controls_tx |= g.controls_transaction;
            if profile.read_only
                && let Some(why) = g.read_only_violation
            {
                return (
                    Gate::Refuse(format!("Statement {number}: {why}")),
                    statements,
                );
            }
            match rules.action(profile.color, g.guard) {
                GuardAction::Allow => {}
                GuardAction::Block => {
                    let why = format!(
                        "Statement {number} {}, and the guard rules for {tag} connections block that. Change `{tag}-{}` under [guard] in settings.toml to allow it.",
                        g.guard.describe(),
                        g.guard.key(),
                    );
                    return (Gate::Refuse(why), statements);
                }
                // A dry run changes nothing, so it needs no confirmation.
                GuardAction::Confirm if dry_run => {}
                GuardAction::Confirm => findings.push(GuardFinding {
                    number,
                    sql: sql.clone(),
                    class: g.guard,
                    by_rule: true,
                    commits_open_transaction: false,
                }),
            }
            if commits_work.contains(&i) && !dry_run {
                match findings.last_mut().filter(|f| f.number == number) {
                    Some(f) => f.commits_open_transaction = true,
                    None => findings.push(GuardFinding {
                        number,
                        sql: sql.clone(),
                        class: g.guard,
                        by_rule: false,
                        commits_open_transaction: true,
                    }),
                }
            }
        }
        if dry_run && commits_on_own {
            // The server would commit the dry run's own transaction, and the rollback would then
            // undo nothing: the "dry" run would have been a real one.
            return (
                Gate::Refuse(
                    "A dry run cannot contain a statement that commits by itself (DDL, LOCK TABLES, GRANT …): it would be applied for real."
                        .into(),
                ),
                statements,
            );
        }
        if dry_run && controls_tx {
            return (
                Gate::Refuse(
                    "A dry run cannot contain BEGIN, COMMIT or ROLLBACK: it runs in a transaction of its own."
                        .into(),
                ),
                statements,
            );
        }
        if dry_run && tx_open {
            return (
                Gate::Refuse(
                    "A dry run needs a session without an open transaction. Commit or roll back first."
                        .into(),
                ),
                statements,
            );
        }
        if findings.is_empty() {
            return (Gate::Go, statements);
        }
        let pending = PendingGuard {
            can_dry_run: !controls_tx && !tx_open && !commits_on_own,
            statements: statements.clone(),
            bound: bound.to_vec(),
            findings,
        };
        (Gate::Ask(pending), statements)
    }

    fn refuse(&mut self, why: String, window: &mut Window, cx: &mut Context<Self>) {
        self.log(true, why.clone());
        self.active = None;
        self.say_not_run(why, window, cx);
    }

    fn say_not_run(&self, why: String, window: &mut Window, cx: &mut Context<Self>) {
        notify(window, cx, UiNotice::new(Severity::Warning, "Not run", why));
        cx.notify();
    }

    /// The connection's name and environment tag, for the confirmation dialog.
    pub fn connection_label(&self, cx: &gpui_kit::App) -> (String, saveslot_core::EnvTag) {
        let p = &self.conns.read(cx).profile;
        (p.name.clone(), p.color)
    }

    /// What the confirmation dialog shows, while one is pending.
    pub fn pending_guard(&self) -> Option<&PendingGuard> {
        self.pending_guard.as_ref()
    }

    /// The user's answer to the confirmation: run the held-back script, or run it as a dry run.
    pub fn confirm_guarded_run(
        &mut self,
        dry_run: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pending) = self.pending_guard.take() else {
            return;
        };
        if self.run.is_some() || (dry_run && !pending.can_dry_run) {
            return;
        }
        self.start_run(pending.statements, pending.bound, dry_run, window, cx);
    }

    pub fn cancel_guarded_run(&mut self, cx: &mut Context<Self>) {
        if self.pending_guard.take().is_some() {
            cx.notify();
        }
    }

    fn start_run(
        &mut self,
        statements: Vec<(String, usize)>,
        bound: Vec<Option<BoundStatement>>,
        dry_run: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.run.is_some() || statements.is_empty() {
            return;
        }
        self.dry_run = dry_run;
        // Pinned results stay, and so do results with unapplied edits; the new ones open beside them.
        self.results.retain(|r| {
            r.pinned
                || matches!(&r.body, ResultBody::Rows { table, .. }
                    if table.read(cx).delegate().pending_count() > 0)
        });
        self.active = None;
        self.selected_cell = None;
        self.clear_error_decoration(cx);
        let total = statements.len();
        self.run = Some(RunState {
            total,
            current: 0,
            started: Instant::now(),
            cancelling: false,
        });

        // Elapsed counter: repaint every 100 ms while running; dropped with the run.
        self.tick_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        }));

        self.snapshot(saveslot_store::SnapshotReason::Run, cx);
        let mapped = self.schema_to_set(cx);
        let conns = self.conns.clone();
        let (db, tab_id) = (self.database.clone(), self.tab_id);
        let existing = self.session.clone();
        let (max_rows, stop_on_error) = (self.max_rows, self.stop_on_error);
        let rt = cx.global::<AppState>().runtime.clone();
        let tag = ActionTag::new(if total == 1 {
            t!("action-run-statement")
        } else {
            t!("action-run-script", count = total)
        });
        self.check_action = Some(tag.clone());
        self.run_task = Some(cx.spawn_in(window, async move |this, cx| {
            // Lazily open this tab's own session on the first run (design §6.4).
            let session = match existing {
                Some(s) => s,
                None => {
                    let (profile, pw) = conns.read_with(cx, |c, _| c.connection_params(&db));
                    match SessionHandle::connect_in(&rt, &profile, pw, Some(&tag)).await {
                        Ok(s) => {
                            conns
                                .update(cx, |c, cx| c.register_data_session(tab_id, s.clone(), cx));
                            this.update(cx, |t, _| t.session = Some(s.clone())).ok();
                            s
                        }
                        Err(e) => {
                            let msg = error_text(&e);
                            this.update_in(cx, |t, window, cx| {
                                t.finish_run(Some(format!("Could not connect: {msg}")), window, cx)
                            })
                            .ok();
                            return;
                        }
                    }
                }
            };
            // Every statement of the run is a step of one action (ADR-080).
            let session = session.in_action(&tag);
            if let Some((schema, set)) = mapped {
                // In another schema than the one asked for, the script would be another script.
                let failure = match session.execute(&set, ExecOptions::default()).await {
                    Ok(done) => match done.outcome {
                        StatementOutcome::Error(e) => Some(e.to_string()),
                        _ => None,
                    },
                    Err(e) => Some(error_text(&e)),
                };
                if failure.is_some() {
                    this.update_in(cx, |t, window, cx| t.finish_run(failure, window, cx))
                        .ok();
                    return;
                }
                this.update(cx, |t, _| t.schema_was_set(&schema)).ok();
            }
            if dry_run {
                let r = session.execute("BEGIN", ExecOptions::default()).await;
                let ok = this
                    .update_in(cx, |t, window, cx| t.on_dry_begin(r, window, cx))
                    .unwrap_or(false);
                if !ok {
                    this.update_in(cx, |t, window, cx| t.finish_run(None, window, cx))
                        .ok();
                    return;
                }
            }
            for (i, (sql, start)) in statements.into_iter().enumerate() {
                // What goes to the server; `sql` stays as written for results and history.
                let (send, binds) = match bound.get(i).cloned().flatten() {
                    Some(b) => (
                        b.sql,
                        saveslot_core::Binds {
                            values: b.values,
                            hints: b.hints,
                        },
                    ),
                    None => (sql.clone(), saveslot_core::Binds::default()),
                };
                let proceed = this.update(cx, |t, cx| {
                    if let Some(r) = t.run.as_mut() {
                        r.current = i + 1;
                    }
                    cx.notify();
                    t.run.as_ref().is_some_and(|r| !r.cancelling)
                });
                if !matches!(proceed, Ok(true)) {
                    let skipped = total - i;
                    this.update(cx, |t, _| {
                        t.log(false, format!("Cancelled: {skipped} statement(s) skipped."))
                    })
                    .ok();
                    break;
                }
                let opts = ExecOptions {
                    max_rows: Some(max_rows),
                    statement_timeout: None,
                };
                // Manual and Smart consoles open the transaction for the user.
                let plan = this.update(cx, |t, _| (t.tx_mode, t.isolation)).ok();
                // The live status: another console may share this session and have opened a transaction.
                let open = session.tx_status().is_open();
                if let Some((mode, isolation)) = plan
                    && let Some(begin) = saveslot_core::begin_before(
                        mode,
                        open,
                        saveslot_core::classify_statement(&send),
                        isolation,
                        session.info().capabilities,
                    )
                {
                    // In order; the first one that fails ends the start, and its result is the one shown.
                    let mut last = None;
                    for statement in &begin {
                        let r = session.execute(statement, ExecOptions::default()).await;
                        let failed = match &r {
                            Ok(done) => matches!(done.outcome, StatementOutcome::Error(_)),
                            Err(_) => true,
                        };
                        last = Some(r);
                        if failed {
                            break;
                        }
                    }
                    let shown = begin.join("; ");
                    let ok = match last {
                        Some(r) => this
                            .update_in(cx, |t, window, cx| {
                                t.on_auto_begin(&shown, mode, r, window, cx)
                            })
                            .unwrap_or(false),
                        None => false,
                    };
                    if !ok {
                        break;
                    }
                }
                // A script's statements read as numbered steps; a single one needs no name.
                let res = if total > 1 {
                    session
                        .step(t!("step-statement", n = i + 1, total = total))
                        .execute_bound(&send, binds, opts)
                        .await
                } else {
                    session.execute_bound(&send, binds, opts).await
                };
                let keep_going = this
                    .update_in(cx, |t, window, cx| {
                        t.on_result(sql, start, res, stop_on_error, window, cx)
                    })
                    .unwrap_or(false);
                if !keep_going {
                    let skipped = total - (i + 1);
                    if skipped > 0 {
                        this.update(cx, |t, _| {
                            let why = if t.run.as_ref().is_some_and(|r| r.cancelling) {
                                "Cancelled"
                            } else {
                                "Stopped on error"
                            };
                            t.log(false, format!("{why}: {skipped} statement(s) skipped."));
                        })
                        .ok();
                    }
                    break;
                }
            }
            if dry_run {
                // Whatever happened above (errors, cancel), nothing stays open or committed.
                let r = session.execute("ROLLBACK", ExecOptions::default()).await;
                this.update_in(cx, |t, window, cx| t.on_dry_rollback(r, window, cx))
                    .ok();
            }
            this.update_in(cx, |t, window, cx| t.finish_run(None, window, cx))
                .ok();
        }));
        cx.notify();
    }

    fn on_dry_begin(
        &mut self,
        res: Result<ExecResult, saveslot_core::CoreError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let failure = match res {
            Ok(r) => {
                self.tx = r.tx;
                match r.outcome {
                    StatementOutcome::Error(e) => Some(e.message),
                    _ => None,
                }
            }
            Err(e) => Some(error_text(&e)),
        };
        if let Some(why) = failure {
            self.log(true, format!("Could not start the dry run: {why}"));
            return false;
        }
        self.note_tx_state(window, cx);
        self.log(
            false,
            "Dry run: the statements run in a transaction that is rolled back at the end.",
        );
        true
    }

    fn on_dry_rollback(
        &mut self,
        res: Result<ExecResult, saveslot_core::CoreError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let failure = match res {
            Ok(r) => {
                self.tx = r.tx;
                match r.outcome {
                    StatementOutcome::Error(e) => Some(e.message),
                    _ => None,
                }
            }
            Err(e) => Some(error_text(&e)),
        };
        match failure {
            None => {
                self.note_tx_state(window, cx);
                self.log(false, "Dry run finished: rolled back, nothing was changed.");
            }
            Some(why) => {
                // Do not leave a session that might hold the dry run's changes.
                self.log(
                    true,
                    format!(
                        "The dry run could not be rolled back ({why}). The session was closed; the server discards uncommitted changes."
                    ),
                );
                self.rollback_and_close_session(cx);
            }
        }
    }

    /// The `BEGIN` SaveSlot sent for the mode. Returns false when it failed (the script stops).
    fn on_auto_begin(
        &mut self,
        begin: &str,
        mode: TxMode,
        res: Result<ExecResult, saveslot_core::CoreError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let failure = match res {
            Ok(r) => {
                self.tx = r.tx;
                match r.outcome {
                    StatementOutcome::Error(e) => Some(e.message),
                    _ => None,
                }
            }
            Err(e) => Some(error_text(&e)),
        };
        if let Some(why) = failure {
            self.log(
                true,
                format!("Could not start the transaction ({begin}): {why}"),
            );
            return false;
        }
        self.note_tx_state(window, cx);
        self.log(
            false,
            format!(
                "{begin} sent ({} mode): this statement needs a transaction.",
                mode.label()
            ),
        );
        true
    }

    /// Keep the transaction clock, statement count and savepoints in step with the server's state.
    fn note_tx_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tx.is_open() {
            if self.tx_opened.is_none() {
                self.tx_opened = Some(Instant::now());
                self.tx_statements = 0;
                self.tx_idle_warned = false;
                self.start_tx_tick(window, cx);
            }
        } else {
            self.tx_opened = None;
            self.tx_statements = 0;
            self.tx_idle_warned = false;
            self.tx_tick = None;
            self.savepoints.clear();
        }
    }

    /// Repaint the "Tx open 12s" badge each second and warn once when the transaction sits idle.
    fn start_tx_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tx_tick = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(1))
                    .await;
                let alive = this
                    .update_in(cx, |t, window, cx| {
                        let Some(opened) = t.tx_opened else {
                            return false;
                        };
                        let limit = cx
                            .global::<AppState>()
                            .settings
                            .user
                            .connections
                            .idle_transaction_warning_minutes;
                        if limit > 0
                            && t.run.is_none()
                            && !t.tx_idle_warned
                            && opened.elapsed() >= Duration::from_secs(limit * 60)
                        {
                            t.tx_idle_warned = true;
                            notify(
                                window,
                                cx,
                                UiNotice::new(
                                    Severity::Warning,
                                    "Transaction still open",
                                    format!(
                                        "“{}” has had a transaction open for {limit} minutes. It holds locks until you Commit or Roll back.",
                                        t.database
                                    ),
                                ),
                            );
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            }
        }));
    }

    /// Handle one statement's result. Returns whether the script should continue.
    fn on_result(
        &mut self,
        sql: String,
        start: usize,
        res: Result<ExecResult, saveslot_core::CoreError>,
        stop_on_error: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // The statement's number in this run, whatever pinned results sit before it.
        let n = self
            .run
            .as_ref()
            .map_or(self.results.len() + 1, |r| r.current);
        let res = match res {
            Ok(r) => r,
            Err(e) => {
                self.log(true, format!("Statement {n}: {}", error_text(&e)));
                return false;
            }
        };
        self.tx = res.tx;
        if matches!(
            res.outcome,
            StatementOutcome::Rows(_) | StatementOutcome::Command { .. }
        ) {
            self.savepoints.observe(&sql);
            if self.tx.is_open()
                && saveslot_core::classify_statement(&sql)
                    != saveslot_core::StatementClass::TxControl
            {
                self.tx_statements += 1;
            }
        }
        self.note_tx_state(window, cx);
        let cancelling = self.run.as_ref().is_some_and(|r| r.cancelling);
        let ms = res.elapsed.as_millis() as u64;
        crate::perf::record("query_statement", res.elapsed);
        for note in &res.notices {
            self.log(false, notice_line(note));
        }
        let first_kw = split(&sql)
            .first()
            .map(|s| s.first_keyword.clone())
            .unwrap_or_default();
        let (outcome_label, rows, truncated, ok) = match &res.outcome {
            StatementOutcome::Rows(rs) => ("ok", Some(rs.rows.len() as u64), rs.truncated, true),
            StatementOutcome::Command { rows_affected, .. } => {
                ("ok", Some(*rows_affected), false, true)
            }
            StatementOutcome::Error(e) if e.sqlstate == "57014" || cancelling => {
                ("cancelled", None, false, false)
            }
            StatementOutcome::Error(_) => ("error", None, false, false),
        };
        self.record_history(&sql, ms, outcome_label, rows, truncated, cx);

        let one_line = sql
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("")
            .to_owned();
        match res.outcome {
            StatementOutcome::Rows(rs) => {
                let (count, trunc) = (rs.rows.len(), rs.truncated);
                self.log_at(
                    false,
                    format!(
                        "[{n}] {one_line}  →  {count} row(s){} in {ms} ms",
                        if trunc { " (truncated)" } else { "" }
                    ),
                    Some(Source {
                        stmt_start: start,
                        error: None,
                    }),
                );
                let edit = self.initial_edit_status(&rs, &sql, cx);
                let mappable = crate::geo::mappable(
                    &rs,
                    saveslot_core::dialect_for(self.conns.read(cx).session.info().engine),
                );
                let (table, aggregates) = self.result_table(rs, window, cx);
                let title = format!(
                    "Result {n} ({count} {}{}{})",
                    if count == 1 { "row" } else { "rows" },
                    if trunc { ", truncated" } else { "" },
                    if self.dry_run { ", rolled back" } else { "" }
                );
                self.results.push(ResultTab {
                    pinned: false,
                    title: title.into(),
                    body: ResultBody::Rows {
                        table,
                        aggregates,
                        rows: count,
                        truncated: trunc,
                        sql: sql.clone(),
                        edit,
                        chart: None,
                        show_chart: false,
                        mappable,
                        geo: None,
                        show_geo: false,
                    },
                    elapsed: res.elapsed,
                });
            }
            StatementOutcome::Command { tag, rows_affected } => {
                // `COMMIT` of a failed transaction answers `ROLLBACK`.
                if tag == "COMMIT"
                    && let Some(confirmed) = self.commit_then_close.as_mut()
                {
                    *confirmed = true;
                }
                let dry = if self.dry_run {
                    " (dry run: rolled back)"
                } else {
                    ""
                };
                self.log_at(
                    false,
                    format!("[{n}] {one_line}  →  {tag}{dry} in {ms} ms"),
                    Some(Source {
                        stmt_start: start,
                        error: None,
                    }),
                );
                self.results.push(ResultTab {
                    pinned: false,
                    title: if self.dry_run {
                        format!("Result {n} ({tag}, rolled back)")
                    } else {
                        format!("Result {n} ({tag})")
                    }
                    .into(),
                    body: ResultBody::Command {
                        tag,
                        rows_affected,
                        rolled_back: self.dry_run,
                    },
                    elapsed: res.elapsed,
                });
            }
            StatementOutcome::Error(e) => {
                let cancelled = e.sqlstate == "57014" || cancelling;
                self.log_at(
                    true,
                    format!(
                        "[{n}] {one_line}  →  {} (SQLSTATE {}){}",
                        e.message,
                        e.sqlstate,
                        if cancelled { " — cancelled" } else { "" }
                    ),
                    Some(Source {
                        stmt_start: start,
                        error: Some(e.clone()),
                    }),
                );
                self.results.push(ResultTab {
                    pinned: false,
                    title: if cancelled {
                        format!("Cancelled {n}")
                    } else {
                        "Error".to_owned()
                    }
                    .into(),
                    body: ResultBody::Error {
                        error: Box::new(e),
                        stmt_start: start,
                    },
                    elapsed: res.elapsed,
                });
            }
        }
        // Show the newest result (or the error), like most SQL clients.
        self.active = Some(self.results.len() - 1);
        if ok && !self.dry_run {
            if sql.to_ascii_lowercase().contains("search_path")
                || first_kw.eq_ignore_ascii_case("use")
            {
                self.search_path_changed = true;
            }
            if is_ddl_keyword(&first_kw) {
                let engine = self.conns.read(cx).session.info().engine;
                let default_schema = (!self.search_path_changed)
                    .then(|| saveslot_core::dialect_for(engine).default_schema());
                cx.emit(QueryEvent::DdlExecuted {
                    database: self.database.clone(),
                    schemas: saveslot_lang::ddl_schemas(
                        &sql,
                        saveslot_lang::sql_dialect(engine),
                        default_schema,
                    ),
                });
            }
        }
        cx.notify();
        // Cancelled runs stop; errors stop when "stop on error" is on.
        !(cancelling
            || (!ok && stop_on_error)
            || matches!(
                self.results.last().map(|r| &r.body),
                Some(ResultBody::Error { .. })
            ) && stop_on_error)
    }

    fn finish_run(&mut self, failure: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = failure {
            self.log(true, f.clone());
            notify(
                window,
                cx,
                UiNotice::new(Severity::Error, "Query failed", f),
            );
        }
        self.run = None;
        self.tick_task = None;
        self.run_task = None;
        if let Some(s) = &self.session {
            self.tx = s.tx_status();
        }
        self.note_tx_state(window, cx);
        self.check_editable(window, cx);
        match self.commit_then_close.take() {
            Some(true) => cx.emit(QueryEvent::CommittedForClose(self.tab_id)),
            Some(false) => notify(
                window,
                cx,
                UiNotice::new(
                    Severity::Error,
                    "Commit not confirmed",
                    "The tab stays open. Output says what the server answered; check the data \
                     before running it again.",
                ),
            ),
            None => {}
        }
        cx.notify();
    }

    fn result_table(
        &mut self,
        rs: Arc<ResultSet>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (
        Entity<TableState<ResultSetDelegate>>,
        Entity<AggregatePanel>,
    ) {
        let engine = self.conns.read(cx).session.info().engine;
        let dialect = saveslot_core::dialect_for(engine);
        let table = cx.new(|cx| {
            TableState::new(ResultSetDelegate::new(rs, dialect), window, cx).cell_selectable(true)
        });
        let aggregates = cx.new(|_| AggregatePanel::new());
        let panel = aggregates.clone();
        self._subs.push(cx.observe(&table, move |_, table, cx| {
            let input = table.read(cx).delegate().selected_cells();
            panel.update(cx, |p, cx| p.set(engine, input, cx));
        }));
        self._subs.push(cx.subscribe_in(
            &table,
            window,
            move |this, table, ev: &TableEvent, window, cx| {
                // Looked up now: kept (pinned or edited) results move when a run replaces the rest.
                let Some(idx) = this.results.iter().position(
                    |r| matches!(&r.body, ResultBody::Rows { table: t, .. } if t == table),
                ) else {
                    return;
                };
                match ev {
                    TableEvent::SelectCell(r, c) => {
                        this.selected_cell = Some((idx, *r, *c));
                        // Keyboard navigation (no shift) restarts the range; a click already set it.
                        table.update(cx, |t, cx| {
                            let d = t.delegate_mut();
                            if d.selection().focus() != Some((*r, *c)) {
                                d.select_cell(*r, *c, false);
                                cx.notify();
                            }
                        });
                    }
                    TableEvent::DoubleClickedCell(r, c) => {
                        this.selected_cell = Some((idx, *r, *c));
                        this.edit_result_cell(window, cx);
                    }
                    _ => {}
                }
            },
        ));
        (table, aggregates)
    }

    /// The view shown for the active result.
    fn result_view(&self, cx: &gpui_kit::App) -> GridView {
        self.active_alt()
            .map_or(GridView::Grid, |alt| alt.read(cx).view())
    }

    /// The other view of the active result, if it has one.
    fn active_alt(&self) -> Option<&Entity<AltView>> {
        let ResultBody::Rows { table, .. } = &self.results.get(self.active?)?.body else {
            return None;
        };
        self.alt
            .as_ref()
            .filter(|(id, _)| *id == table.entity_id())
            .map(|(_, alt)| alt)
    }

    /// Show the active result as `view`; leaving the grid takes a snapshot of its rows.
    pub fn show_result_view(
        &mut self,
        view: GridView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.active else { return };
        if let Some(ResultBody::Rows {
            show_chart,
            show_geo,
            ..
        }) = self.results.get_mut(ix).map(|r| &mut r.body)
        {
            *show_chart = false;
            *show_geo = false;
        }
        let Some(ResultBody::Rows { table, .. }) = self.results.get(ix).map(|r| &r.body) else {
            return;
        };
        if view == GridView::Grid {
            self.alt = None;
        } else if let Some(alt) = self.active_alt() {
            alt.update(cx, |a, cx| a.set_view(view, window, cx));
        } else {
            let rows = table.read(cx).delegate().view_rows();
            let id = table.entity_id();
            let dialect = saveslot_core::dialect_for(self.conns.read(cx).session.info().engine);
            let alt = cx.new(|cx| AltView::new(view, rows, dialect, window, cx));
            self.alt = Some((id, alt));
        }
        cx.notify();
    }

    /// Show result `ix` as a chart, made from its rows the first time.
    pub fn show_result_chart(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let engine = self.conns.read(cx).session.info().engine;
        let Some(ResultBody::Rows {
            table,
            chart,
            show_chart,
            show_geo,
            ..
        }) = self.results.get_mut(ix).map(|r| &mut r.body)
        else {
            return;
        };
        if chart.is_none() {
            let rs = table.read(cx).delegate().result_set().clone();
            let dialect = saveslot_core::dialect_for(engine);
            *chart = Some(cx.new(|cx| ChartView::new(rs, dialect, window, cx)));
        }
        *show_chart = true;
        *show_geo = false;
        cx.notify();
    }

    /// Show result `ix` on a map beside its grid, made the first time.
    pub fn show_result_map(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let engine = self.conns.read(cx).session.info().engine;
        let Some(ResultBody::Rows {
            table,
            show_chart,
            geo,
            show_geo,
            ..
        }) = self.results.get_mut(ix).map(|r| &mut r.body)
        else {
            return;
        };
        if geo.is_none() {
            let (table, dialect) = (table.clone(), saveslot_core::dialect_for(engine));
            *geo = Some(cx.new(|cx| GeoView::new(table, dialect, window, cx)));
        }
        *show_geo = true;
        *show_chart = false;
        // The grid beside the map is the grid, not another view of it.
        self.alt = None;
        cx.notify();
    }

    #[cfg(test)]
    pub fn geo_for_test(&self, ix: usize) -> Option<(Entity<GeoView>, bool)> {
        match &self.results.get(ix)?.body {
            ResultBody::Rows {
                geo: Some(g),
                show_geo,
                ..
            } => Some((g.clone(), *show_geo)),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn chart_for_test(&self, ix: usize) -> Option<(Entity<ChartView>, bool)> {
        match &self.results.get(ix)?.body {
            ResultBody::Rows {
                chart: Some(c),
                show_chart,
                ..
            } => Some((c.clone(), *show_chart)),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn alt_view_for_test(&self) -> Option<Entity<AltView>> {
        self.alt.as_ref().map(|(_, a)| a.clone())
    }

    /// Shift+arrow in the active result: move the range's focus corner.
    fn extend_result_selection(&mut self, delta: (isize, isize), cx: &mut Context<Self>) {
        let Some(ResultBody::Rows { table, .. }) = self
            .active
            .and_then(|a| self.results.get(a))
            .map(|r| &r.body)
        else {
            return;
        };
        table.update(cx, |t, cx| {
            if let Some((r, c)) = t.delegate_mut().extend_selection(delta) {
                t.scroll_to_row(r, cx);
                t.scroll_to_col(c, cx);
            }
            cx.notify();
        });
    }

    /// The active result's selected range as tab-separated text, when it spans several cells.
    fn selected_range_text(&self, cx: &gpui_kit::App) -> Option<String> {
        let ResultBody::Rows { table, .. } = &self.results.get(self.active?)?.body else {
            return None;
        };
        table.read(cx).delegate().range_text()
    }

    fn record_history(
        &mut self,
        sql: &str,
        ms: u64,
        outcome: &str,
        rows: Option<u64>,
        truncated: bool,
        cx: &mut Context<Self>,
    ) {
        let st = cx.global::<AppState>();
        let entry = HistoryEntry {
            ts: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
            profile_id: self.conns.read(cx).profile.id.to_string(),
            database: self.database.clone(),
            sql: sql.to_owned(),
            duration_ms: ms,
            outcome: outcome.to_owned(),
            rows,
            truncated,
        };
        if let Err(e) = st.history.append(entry) {
            tracing::warn!(error = %e, "could not write query history");
        }
    }

    // ---- cancel / transactions -------------------------------------------------------------------

    pub fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(run) = self.run.as_mut() else {
            return;
        };
        if run.cancelling {
            return;
        }
        run.cancelling = true;
        let _ = window;
        if let Some(session) = self.session.clone() {
            let rt = &cx.global::<AppState>().runtime;
            // Keeps re-sending until the statement ends: a cancel only reaches a running statement.
            session.cancel_in_background(rt, Duration::from_secs(15));
        }
        cx.notify();
    }

    /// `SAVEPOINT sp_n` (auto-numbered) in the open transaction.
    pub fn create_savepoint(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tx.is_open() {
            return;
        }
        let name = self.savepoints.suggest_name();
        let dialect = self.conns.read(cx).session.info().dialect();
        match Savepoints::create_sql(dialect, &name) {
            Ok(sql) => self.run_statements(vec![(sql, 0)], window, cx),
            Err(e) => self.log(true, e.to_string()),
        }
    }

    /// `ROLLBACK TO SAVEPOINT name`.
    pub fn rollback_to_savepoint(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dialect = self.conns.read(cx).session.info().dialect();
        match Savepoints::rollback_sql(dialect, name) {
            Ok(sql) => self.run_statements(vec![(sql, 0)], window, cx),
            Err(e) => self.log(true, e.to_string()),
        }
    }

    pub fn set_tx_mode(&mut self, mode: TxMode, cx: &mut Context<Self>) {
        self.tx_mode = mode;
        cx.notify();
    }

    /// Choose the isolation level of the next transaction; not while one is open (it is fixed at
    /// `BEGIN`), and only a level the server offers.
    pub fn set_isolation(&mut self, level: Isolation, cx: &mut Context<Self>) {
        let offered = Isolation::available(self.conns.read(cx).session.info().capabilities);
        if self.tx.is_open() || !offered.contains(&level) {
            return;
        }
        self.isolation = level;
        cx.notify();
    }

    /// The editor text and the cursor as a byte offset (for the console draft).
    pub fn draft_text(&self, cx: &gpui_kit::App) -> (String, usize) {
        let e = self.editor.read(cx);
        let text = e.value().to_string();
        let caret = e.text().position_to_offset(&e.cursor_position());
        let caret = caret.min(text.len());
        (text, caret)
    }

    pub fn set_caret(&mut self, offset: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |e, cx| {
            let pos = e.text().offset_to_position(offset);
            e.set_cursor_position(pos, window, cx);
        });
    }

    #[cfg(test)]
    pub fn tx_summary_for_test(&self) -> (Option<usize>, Vec<String>) {
        (
            self.tx_opened.map(|_| self.tx_statements),
            self.savepoints.names().to_vec(),
        )
    }

    #[cfg(test)]
    pub fn first_cell_for_test(&self, cx: &gpui_kit::App) -> Option<String> {
        match &self.results.first()?.body {
            ResultBody::Rows { table, .. } => table.read(cx).delegate().raw(0, 0)?,
            _ => None,
        }
    }

    /// Pretend the transaction was opened `secs` ago.
    #[cfg(test)]
    pub fn backdate_tx_for_test(&mut self, secs: u64) {
        self.tx_opened = Instant::now().checked_sub(Duration::from_secs(secs));
    }

    #[cfg(test)]
    pub fn idle_warned_for_test(&self) -> bool {
        self.tx_idle_warned
    }

    pub fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run_statements(vec![("COMMIT".into(), 0)], window, cx);
    }

    /// Commit, and emit [`QueryEvent::CommittedForClose`] only if the server confirms it. A commit
    /// that fails, or whose answer never comes, leaves the tab open.
    pub fn commit_and_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.run.is_some() {
            notify(
                window,
                cx,
                UiNotice::new(
                    Severity::Warning,
                    "A statement is still running",
                    "Wait for it to finish, or cancel it, then close the tab.",
                ),
            );
            return;
        }
        self.commit_then_close = Some(false);
        self.commit(window, cx);
        if self.run.is_none() {
            self.commit_then_close = None;
        }
    }

    pub fn rollback(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run_statements(vec![("ROLLBACK".into(), 0)], window, cx);
    }

    fn rebind(&mut self, db: String, window: &mut Window, cx: &mut Context<Self>) {
        if db == self.database {
            return;
        }
        if self.tx_open() || self.run.is_some() {
            notify(
                window,
                cx,
                UiNotice::new(
                    Severity::Warning,
                    "Finish the transaction first",
                    "Commit or roll back before switching the database.",
                ),
            );
            let name = self.database.clone();
            self.db_select
                .update(cx, |s, cx| s.set_selected_value(&name, window, cx));
            return;
        }
        let tab = self.tab_id;
        self.conns.update(cx, |c, cx| c.close_data_session(tab, cx));
        self.session = None;
        self.database = db;
        self.log(false, format!("Switched to database {}.", self.database));
        cx.notify();
    }

    #[cfg(test)]
    pub fn rebind_for_test(&mut self, db: String, window: &mut Window, cx: &mut Context<Self>) {
        self.rebind(db, window, cx);
    }

    /// Run this console on the session of console `owner` (a shared transaction).
    pub fn attach_to(
        &mut self,
        owner: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let tab = self.tab_id;
        if owner == tab {
            return Ok(());
        }
        if self.run.is_some() || self.tx_open() {
            return Err("Finish the running statement and transaction first.".into());
        }
        // Give up this console's own session first (another sharer inherits it).
        self.conns.update(cx, |c, cx| c.close_data_session(tab, cx));
        self.session = None;
        let Some(s) = self.conns.update(cx, |c, cx| c.attach(tab, owner, cx)) else {
            return Err("That console no longer has a session.".into());
        };
        self.database = s.tree_database();
        let name = self.database.clone();
        self.db_select
            .update(cx, |s, cx| s.set_selected_value(&name, window, cx));
        self.tx = s.tx_status();
        self.session = Some(s);
        cx.notify();
        Ok(())
    }

    /// Stop sharing: the next run opens a session of its own.
    pub fn detach(&mut self, cx: &mut Context<Self>) {
        let tab = self.tab_id;
        self.conns.update(cx, |c, cx| c.close_data_session(tab, cx));
        self.session = None;
        self.tx = TxStatus::Idle;
        cx.notify();
    }

    /// Roll back (if needed) and close this tab's session. Used by the close-with-transaction dialog.
    pub fn rollback_and_close_session(&mut self, cx: &mut Context<Self>) {
        let tab = self.tab_id;
        // A shared session belongs to the other consoles too: leave it (and its transaction) be.
        let shared = self.conns.read(cx).shares_session(tab);
        let own = self.session.take();
        if let Some(s) = own.filter(|_| !shared) {
            let rt = cx.global::<AppState>().runtime.clone();
            // Closing the connection rolls an open transaction back server-side; make it explicit too.
            rt.spawn(async move {
                let _ = s.execute("ROLLBACK", ExecOptions::default()).await;
                s.close();
            });
        }
        self.conns.update(cx, |c, cx| c.close_data_session(tab, cx));
        self.tx = TxStatus::Idle;
        self.tx_opened = None;
        self.tx_tick = None;
        self.savepoints.clear();
    }

    // ---- errors ----------------------------------------------------------------------------------

    fn clear_error_decoration(&mut self, cx: &mut Context<Self>) {
        self.editor.update(cx, |e, _| {
            if let Some(d) = e.diagnostics_mut() {
                d.clear();
            }
        });
    }

    /// Move the cursor to the error and underline the token there.
    pub fn go_to_error(
        &mut self,
        error: &DbError,
        stmt_start: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pos) = error.position else {
            notify(
                window,
                cx,
                UiNotice::new(
                    Severity::Info,
                    "No position",
                    "The server did not report a position for this error.",
                ),
            );
            return;
        };
        let doc = self.text(cx);
        let off = error_offset_in_document(&doc, stmt_start, pos);
        // Underline the whole token at the error, or one character.
        let end = tokenize(&doc)
            .into_iter()
            .find(|t| {
                t.range.start <= off
                    && off < t.range.end
                    && !matches!(t.kind, TokenKind::Whitespace)
            })
            .map_or_else(|| (off + 1).min(doc.len()), |t| t.range.end.max(off + 1));
        let end = (end..=doc.len())
            .find(|i| doc.is_char_boundary(*i))
            .unwrap_or(doc.len());
        let message = error.message.clone();
        self.editor.update(cx, |e, cx| {
            let (from, to) = (
                e.text().offset_to_position(off),
                e.text().offset_to_position(end),
            );
            if let Some(d) = e.diagnostics_mut() {
                d.clear();
                let mut diag = Diagnostic::new(from..to, message);
                diag.severity = DiagnosticSeverity::Error;
                d.push(diag);
            }
            e.set_cursor_position(from, window, cx);
        });
        cx.notify();
    }

    fn copy_error(&mut self, error: &DbError, cx: &mut Context<Self>) {
        let mut s = format!("{} (SQLSTATE {})", error.message, error.sqlstate);
        for (label, v) in [
            ("DETAIL", &error.detail),
            ("HINT", &error.hint),
            ("WHERE", &error.context),
        ] {
            if let Some(v) = v {
                s.push_str(&format!("\n{label}: {v}"));
            }
        }
        cx.write_to_clipboard(ClipboardItem::new_string(s));
    }

    #[cfg(test)]
    pub fn result_sql_for_test(&self, ix: usize) -> Option<String> {
        match &self.results.get(ix)?.body {
            ResultBody::Rows { sql, .. } => Some(sql.clone()),
            _ => None,
        }
    }

    // ---- export ------------------------------------------------------------------------------------

    /// Export a result by re-running its statement without the row limit (a truncated grid can be
    /// exported in full).
    pub fn export_result(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ResultBody::Rows { sql, .. }) = self.results.get(ix).map(|r| &r.body) else {
            return;
        };
        let sql = sql.clone();
        let one_line = sql
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("query")
            .chars()
            .take(80)
            .collect::<String>();
        let req = crate::export_dialog::request_for(
            &self.conns,
            &self.database,
            format!("result {}", ix + 1),
            format!("Query: {one_line} (re-run without a row limit)"),
            sql,
            cx,
        );
        crate::export_dialog::open_export_dialog(req, window, cx);
    }

    /// "Copy to…" for a result: its statement runs again, unlimited, into a table elsewhere.
    pub fn copy_result_to(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ResultBody::Rows { sql, .. }) = self.results.get(ix).map(|r| &r.body) else {
            return;
        };
        if let Some(problem) = saveslot_core::export_statement_problem(sql) {
            notify(
                window,
                cx,
                crate::notify::Notice::new(
                    crate::notify::Severity::Info,
                    "Cannot copy this result",
                    problem,
                ),
            );
            return;
        }
        let source = crate::copy_dialog::CopySource::Query {
            sql: sql.clone(),
            label: format!("result {}", ix + 1),
        };
        let req = crate::copy_dialog::request_for(&self.conns, &self.database, source, None, cx);
        crate::copy_dialog::open_copy_dialog(req, window, cx);
    }

    /// The rows the template editor previews when opened from this console: the first result
    /// with rows.
    pub fn template_sample(&self, cx: &gpui_kit::App) -> Option<crate::template_tab::Sample> {
        let (ix, table) = self
            .results
            .iter()
            .enumerate()
            .find_map(|(i, r)| match &r.body {
                ResultBody::Rows { table, .. } => Some((i, table)),
                _ => None,
            })?;
        let rs = table.read(cx).delegate().result_set().clone();
        Some(crate::template_tab::Sample {
            label: format!("result {}", ix + 1),
            kind: "query",
            columns: rs.columns.clone(),
            rows: rs
                .rows
                .iter()
                .take(crate::template_tab::SAMPLE_ROWS)
                .cloned()
                .collect(),
            engine: self.conns.read(cx).session.info().engine,
        })
    }

    /// "Copy loaded rows as…": only the rows already in the grid, no new query.
    pub fn copy_result_as(
        &mut self,
        ix: usize,
        format: ExportFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ResultBody::Rows {
            table, truncated, ..
        }) = self.results.get(ix).map(|r| &r.body)
        else {
            return;
        };
        let rs = table.read(cx).delegate().result_set().clone();
        let opts = ExportOptions {
            format,
            json: saveslot_transfer::JsonOptions { typed: true },
            ..Default::default()
        };
        let text = match saveslot_transfer::render_to_string(&opts, &rs.columns, &rs.rows) {
            Ok(t) => t,
            Err(e) => {
                notify(
                    window,
                    cx,
                    UiNotice::new(Severity::Error, "Copy failed", e.to_string()),
                );
                return;
            }
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        notify(
            window,
            cx,
            UiNotice::new(
                Severity::Success,
                "Copied",
                format!(
                    "{} loaded row(s) copied{}.",
                    rs.rows.len(),
                    if *truncated {
                        " (the result was truncated; use Export… for all rows)"
                    } else {
                        ""
                    }
                ),
            ),
        );
    }

    // ---- result cell copy / inspect --------------------------------------------------------------

    fn selected_value(
        &self,
        cx: &gpui_kit::App,
    ) -> Option<(String, String, TypeClass, Option<String>)> {
        let (tab, r, c) = self.selected_cell?;
        let ResultBody::Rows { table, .. } = &self.results.get(tab)?.body else {
            return None;
        };
        let d = table.read(cx).delegate();
        let meta = d.column_meta(c)?;
        Some((
            meta.name.clone(),
            meta.type_name.clone().unwrap_or_default(),
            d.class(c),
            d.raw(r, c)?,
        ))
    }

    /// Filter the selected result's rows locally by the selected cell's value (Phase 12d).
    pub fn filter_result_by_value(&mut self, op: saveslot_core::ValueOp, cx: &mut Context<Self>) {
        let Some((tab, r, c)) = self.selected_cell else {
            return;
        };
        let Some(ResultBody::Rows { table, .. }) = self.results.get(tab).map(|r| &r.body) else {
            return;
        };
        let added = table.update(cx, |t, cx| {
            let added = t.delegate_mut().add_value_filter(op, r, c);
            cx.notify();
            added
        });
        if added {
            // Display rows moved: the old position no longer names the same cell.
            self.selected_cell = None;
        }
        cx.notify();
    }

    fn open_result_quick_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((tab, _, col)) = self.selected_cell else {
            return;
        };
        let Some(ResultBody::Rows { table, .. }) = self.results.get(tab).map(|r| &r.body) else {
            return;
        };
        let Some((name, type_name)) = table
            .read(cx)
            .delegate()
            .column_meta(col)
            .map(|m| (m.name.clone(), m.type_name.clone().unwrap_or_default()))
        else {
            return;
        };
        let bar = cx.new(|cx| crate::grid::QuickFilterBar::new(name, type_name, window, cx));
        let sub = cx.subscribe_in(
            &bar,
            window,
            move |this, _, ev: &crate::grid::QuickFilterEvent, _, cx| {
                if let crate::grid::QuickFilterEvent::Apply(filters) = ev {
                    let filters = filters.clone();
                    this.change_result_filters(tab, cx, move |d| d.add_value_filters(col, filters));
                }
                this.quick = None;
                cx.notify();
            },
        );
        self.quick = Some((tab, bar, sub));
        cx.notify();
    }

    #[cfg(test)]
    pub fn quick_filter_result_for_test(
        &mut self,
        op: crate::grid::QuickOp,
        value: &str,
        to: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_result_quick_filter(window, cx);
        if let Some(bar) = self.quick.as_ref().map(|(_, b, _)| b.clone()) {
            bar.update(cx, |b, cx| b.fill_for_test(op, value, to, window, cx));
        }
    }

    #[cfg(test)]
    pub fn select_result_cell_for_test(&mut self, tab: usize, row: usize, col: usize) {
        self.selected_cell = Some((tab, row, col));
    }

    fn change_result_filters(
        &mut self,
        tab: usize,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut ResultSetDelegate),
    ) {
        if let Some(ResultBody::Rows { table, .. }) = self.results.get(tab).map(|r| &r.body) {
            table.update(cx, |t, cx| {
                change(t.delegate_mut());
                cx.notify();
            });
            self.selected_cell = None;
            cx.notify();
        }
    }

    pub fn copy_selected_cell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_range_text(cx) {
            return cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        match self.selected_value(cx) {
            Some((_, _, _, v)) => {
                cx.write_to_clipboard(ClipboardItem::new_string(v.unwrap_or_default()))
            }
            None => notify(
                window,
                cx,
                UiNotice::new(Severity::Info, "Copy", "Select a result cell first."),
            ),
        }
    }

    pub fn inspect_cell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((name, type_name, class, value)) = self.selected_value(cx) else {
            return;
        };
        let inspector =
            cx.new(|cx| Inspector::new(name.clone(), type_name, class, value, window, cx));
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(name.clone())
                .width(px(760.))
                .child(inspector.clone())
        });
    }

    // ---- history ---------------------------------------------------------------------------------

    pub fn history_entries(&self, cx: &gpui_kit::App) -> Vec<HistoryEntry> {
        let q = self.history_query.read(cx).value().to_string();
        let profile = self.conns.read(cx).profile.id.to_string();
        cx.global::<AppState>()
            .history
            .find(&saveslot_store::HistoryQuery {
                text: q,
                profile: self.history_this_profile.then_some(profile),
                outcome: self.history_outcome.map(str::to_owned),
                limit: 300,
                ..Default::default()
            })
    }

    fn insert_history(&mut self, sql: String, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |e, cx| e.insert(sql, window, cx));
    }
}

fn notice_line(n: &Notice) -> String {
    match &n.detail {
        Some(d) => format!("{}: {} ({d})", n.severity, n.message),
        None => format!("{}: {}", n.severity, n.message),
    }
}

impl Focusable for QueryTab {
    fn focus_handle(&self, cx: &gpui_kit::App) -> FocusHandle {
        self.editor.read(cx).focus_handle(cx)
    }
}

fn tx_badge(
    tx: TxStatus,
    open_for: Option<String>,
    cx: &gpui_kit::App,
) -> Option<gpui_kit::AnyElement> {
    let t = cx.theme();
    let (text, color) = match tx {
        TxStatus::Idle => return None,
        TxStatus::InTransaction => (
            open_for.unwrap_or_else(|| "In transaction".to_owned()),
            t.warning,
        ),
        TxStatus::Failed => (
            "Transaction failed, roll back required".to_owned(),
            t.danger,
        ),
    };
    Some(
        div()
            .px_2()
            .py_px()
            .bg(crate::theme::tint(color, 0.2, cx))
            .child(Label::new(text).text_color(color))
            .into_any_element(),
    )
}

impl Render for QueryTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let danger = cx.theme().danger;
        let running = self
            .run
            .as_ref()
            .map(|r| (r.current, r.total, r.started.elapsed(), r.cancelling));

        // ---- toolbar: run group, where it runs, transaction, then options (ADR-032)
        let me = cx.entity().downgrade();
        let caps = self.conns.read(cx).session.info().capabilities;
        let tx_open = self.tx_open();
        // Without a server nothing runs, so what is about running is not there.
        let runs = self.conns.read(cx).runs_statements();
        let mut toolbar = ui::toolbar(cx);
        if runs {
            toolbar = toolbar
                .child(
                    Button::new("run")
                        .primary()
                        .small()
                        .icon(IconName::Play)
                        .map(|b| ui::label_font(b, cx))
                        .label(t!("query-run"))
                        .debug_selector(|| "query-run".into())
                        .tooltip_with_action(
                            t!("query-run-tip"),
                            &RunStatement,
                            context_of(&RunStatement),
                        )
                        .disabled(running.is_some())
                        .on_click(
                            cx.listener(|this, _, w, cx| this.run(RunScope::Statement, w, cx)),
                        ),
                )
                .child(
                    ui::action_button("run-all", IconName::ListVideo, t!("query-run-all"), &RunAll)
                        .debug_selector(|| "query-run-all".into())
                        .disabled(running.is_some())
                        .on_click(cx.listener(|this, _, w, cx| this.run(RunScope::All, w, cx))),
                )
                .child(
                    ui::action_button(
                        "cancel",
                        IconName::CircleStop,
                        t!("query-cancel"),
                        &CancelQuery,
                    )
                    .debug_selector(|| "query-cancel".into())
                    .disabled(running.is_none())
                    .with_variant(crate::ui::destructive(cx))
                    .on_click(cx.listener(|this, _, w, cx| this.cancel(w, cx))),
                )
                .child(ui::separator(cx))
                .child(
                    div()
                        .w(px(170.))
                        .debug_selector(|| "query-database".into())
                        .child(Select::new(&self.db_select).small()),
                );
        }
        if self.has_schemas(cx) {
            toolbar = toolbar.child(
                div()
                    .w(px(150.))
                    .debug_selector(|| "query-schema".into())
                    .child(
                        Select::new(&self.schema_select)
                            .small()
                            .placeholder(t!("query-schema")),
                    ),
            );
        }
        if let Some(mapping) = self.mapping_button(cx) {
            toolbar = toolbar.child(mapping);
        }
        toolbar = toolbar.child(
            Button::new("local-history")
                .ghost()
                .small()
                .icon(IconName::Clock)
                .tooltip(t!("history-show"))
                .on_click(cx.listener(|this, _, _, cx| this.show_history(cx))),
        );
        if self.has_head() {
            toolbar = toolbar.child(
                Button::new("diff-head")
                    .ghost()
                    .small()
                    .icon(IconName::GitCompare)
                    .tooltip(t!("git-diff-head"))
                    .on_click(cx.listener(|this, _, window, cx| this.diff_with_head(window, cx))),
            );
        }
        // Transaction mode and isolation share one menu: both decide how the next BEGIN looks.
        let (mode, isolation) = (self.tx_mode, self.isolation);
        let levels = Isolation::available(caps);
        if runs {
            toolbar = toolbar.child(ui::separator(cx)).child(
                Button::new("tx-mode")
                    .debug_selector(|| "query-tx-mode".into())
                    .ghost()
                    .small()
                    .icon(IconName::ArrowRightLeft)
                    .map(|b| ui::label_font(b, cx))
                    .label(mode.label())
                    .dropdown_caret(true)
                    .tooltip(t!("query-transaction-tip"))
                    .dropdown_menu({
                        let me = me.clone();
                        move |menu, _, _| {
                            let mut menu = menu.label(t!("query-transaction-mode"));
                            for m in TxMode::ALL {
                                let me = me.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(m.label()).checked(m == mode).on_click(
                                        move |_, _, cx| {
                                            me.update(cx, |q, cx| q.set_tx_mode(m, cx)).ok();
                                        },
                                    ),
                                );
                            }
                            menu = menu.separator().label(t!("query-isolation"));
                            for l in levels.iter().copied() {
                                let me = me.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(l.label())
                                        .checked(l == isolation)
                                        .disabled(tx_open)
                                        .on_click(move |_, _, cx| {
                                            me.update(cx, |q, cx| q.set_isolation(l, cx)).ok();
                                        }),
                                );
                            }
                            menu
                        }
                    }),
            );
        }
        if tx_open && running.is_none() {
            // Only while a transaction is open: what can end it, and the savepoints inside it.
            let names: Vec<String> = self.savepoints.names().to_vec();
            toolbar = toolbar
                .child(
                    Button::new("commit")
                        .success()
                        .small()
                        .icon(IconName::Check)
                        .map(|b| ui::label_font(b, cx))
                        .label(t!("query-commit"))
                        .tooltip_with_action(
                            t!("query-commit"),
                            &CommitTransaction,
                            context_of(&CommitTransaction),
                        )
                        .on_click(cx.listener(|this, _, w, cx| this.commit(w, cx))),
                )
                .child(
                    Button::new("rollback")
                        .small()
                        .icon(IconName::Undo2)
                        .map(|b| ui::label_font(b, cx))
                        .label(t!("query-rollback"))
                        .tooltip_with_action(
                            t!("query-rollback"),
                            &RollbackTransaction,
                            context_of(&RollbackTransaction),
                        )
                        .with_variant(crate::ui::destructive(cx))
                        .on_click(cx.listener(|this, _, w, cx| this.rollback(w, cx))),
                )
                .child(
                    ui::icon_button("savepoint", IconName::BookmarkPlus, t!("query-savepoint"))
                        .on_click(cx.listener(|this, _, w, cx| this.create_savepoint(w, cx))),
                );
            if !names.is_empty() {
                let me = me.clone();
                toolbar = toolbar.child(
                    ui::icon_button(
                        "rollback-to",
                        IconName::BookmarkCheck,
                        t!("query-rollback-to"),
                    )
                    .dropdown_caret(true)
                    .with_variant(crate::ui::destructive(cx))
                    .dropdown_menu(move |menu, _, _| {
                        let mut menu = menu.label(t!("query-rollback-to"));
                        for name in &names {
                            let (me, n) = (me.clone(), name.clone());
                            menu = menu.item(PopupMenuItem::new(name.clone()).on_click(
                                move |_, window, cx| {
                                    me.update(cx, |q, cx| q.rollback_to_savepoint(&n, window, cx))
                                        .ok();
                                },
                            ));
                        }
                        menu
                    }),
                );
            }
        }
        let tx_text = self.tx_opened.map(|t| {
            t!(
                "query-tx-open",
                time = crate::export::human_duration(t.elapsed()),
                count = self.tx_statements
            )
        });
        if let Some(b) = tx_badge(self.tx, tx_text, cx) {
            toolbar = toolbar.child(b);
        }
        if self.conns.read(cx).shares_session(self.tab_id) {
            // Shown, not only a tooltip: the transaction is shared too, which people must notice.
            toolbar = toolbar.child(
                h_flex()
                    .gap(ui::space::XS)
                    .text_size(ui::text::SM)
                    .text_color(muted)
                    .child(Icon::new(IconName::Link).size_3())
                    .child(t!("console-shared-session")),
            );
        }
        toolbar = toolbar.child(ui::spacer());
        if let Some((cur, total, elapsed, cancelling)) = running {
            toolbar = toolbar
                .child(crate::anim::art(
                    "query-running-art",
                    crate::anim::Art::Loading,
                    1,
                ))
                .child(ui::caption(
                    if cancelling {
                        t!("query-cancelling")
                    } else {
                        t!(
                            "query-progress",
                            current = cur,
                            total = total,
                            seconds = format!("{:.1}", elapsed.as_secs_f32())
                        )
                    },
                    cx,
                ));
        }
        let (max_rows, stop_on_error, hints) = (self.max_rows, self.stop_on_error, self.hints_on());
        toolbar = toolbar
            .child(
                ui::icon_button(
                    "run-options",
                    IconName::SlidersHorizontal,
                    if runs {
                        t!("query-options")
                    } else {
                        t!("query-editor-options")
                    },
                )
                .dropdown_menu({
                    let me = me.clone();
                    move |menu, _, _| {
                        let me2 = me.clone();
                        let hints = PopupMenuItem::new(t!("query-hints"))
                            .checked(hints)
                            .on_click(move |_, _, cx| {
                                me2.update(cx, |q, cx| q.toggle_hints(cx)).ok();
                            });
                        if !runs {
                            return menu.item(hints);
                        }
                        let mut menu = menu.label(t!("query-max-rows"));
                        for n in MAX_ROWS_CHOICES {
                            let me = me.clone();
                            menu = menu.item(
                                PopupMenuItem::new(saveslot_core::group_digits(n as i64))
                                    .checked(n == max_rows)
                                    .on_click(move |_, _, cx| {
                                        me.update(cx, |q, cx| {
                                            q.max_rows = n;
                                            cx.notify();
                                        })
                                        .ok();
                                    }),
                            );
                        }
                        let me1 = me.clone();
                        menu.separator()
                            .item(
                                PopupMenuItem::new(t!("query-stop-on-error"))
                                    .checked(stop_on_error)
                                    .on_click(move |_, _, cx| {
                                        me1.update(cx, |q, cx| {
                                            q.stop_on_error = !q.stop_on_error;
                                            cx.notify();
                                        })
                                        .ok();
                                    }),
                            )
                            .item(hints)
                    }
                }),
            )
            .child(
                ui::action_button(
                    "format",
                    IconName::WandSparkles,
                    t!("query-format"),
                    &FormatSql,
                )
                .debug_selector(|| "query-format".into())
                .on_click(cx.listener(|this, _, w, cx| this.format_sql(w, cx))),
            )
            .child(
                ui::action_button(
                    "history",
                    IconName::ClockArrowLeft,
                    t!("query-history"),
                    &ToggleQueryHistory,
                )
                .selected(self.show_history)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.show_history = !this.show_history;
                    cx.notify();
                })),
            );

        // ---- results area: result tabs, then the Output / Problems / Structure panels
        let mut tabs = h_flex()
            .id("result-tabs")
            .flex_1()
            .min_w_0()
            .overflow_x_scroll();
        for (i, r) in self.results.iter().enumerate() {
            let (icon, color) = match &r.body {
                ResultBody::Rows { .. } => (IconName::Table, None),
                ResultBody::Command {
                    rolled_back: true, ..
                } => (IconName::Undo2, Some(cx.theme().warning)),
                ResultBody::Command { .. } => (IconName::Check, Some(cx.theme().success)),
                ResultBody::Error { .. } => (IconName::CircleX, Some(danger)),
                ResultBody::Diff { .. } => (IconName::GitCompare, None),
            };
            tabs = tabs.child(
                ui::strip_tab(
                    ("result-tab", i),
                    icon,
                    r.title.clone(),
                    self.active == Some(i),
                    cx,
                )
                .when_some(color, |el, c| el.text_color(c))
                .when(r.pinned, |el| {
                    el.child(Icon::new(IconName::Pin).size_3().text_color(muted))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.active = Some(i);
                    cx.notify();
                })),
            );
        }
        if !self.results.is_empty() {
            tabs = tabs.child(ui::separator(cx));
        }
        let problems = self.problems().len();
        let panel_tab = |id: &'static str,
                         icon: IconName,
                         label: String,
                         n: usize,
                         panel: editing::Panel,
                         cx: &mut Context<Self>| {
            ui::strip_tab(
                id,
                icon,
                label,
                self.active.is_none() && self.panel == panel,
                cx,
            )
            .children(ui::count(n, cx))
            .on_click(cx.listener(move |this, _, _, cx| this.show_panel(panel, cx)))
        };
        tabs = tabs
            .child(panel_tab(
                "messages-tab",
                IconName::ScrollText,
                t!("query-output"),
                self.messages.len(),
                editing::Panel::Output,
                cx,
            ))
            .child(panel_tab(
                "problems-tab",
                IconName::CircleAlert,
                t!("query-problems"),
                problems,
                editing::Panel::Problems,
                cx,
            ))
            .child(panel_tab(
                "structure-tab",
                IconName::ListTree,
                t!("query-structure"),
                0,
                editing::Panel::Structure,
                cx,
            ));
        if runs {
            tabs = tabs.child(
                panel_tab(
                    "plan-tab",
                    IconName::ListTree,
                    "Plan".to_string(),
                    0,
                    editing::Panel::Plan,
                    cx,
                )
                .debug_selector(|| "query-plan".into()),
            );
        }
        let mut strip = h_flex()
            .flex_shrink_0()
            .h(ui::TAB_HEIGHT)
            .pr(ui::space::XS)
            .gap(px(2.))
            .bg(cx.theme().tab_bar)
            .border_b_1()
            .border_t_1()
            .border_color(border)
            .child(tabs);

        // What can be done with the shown result: pin, rename, close.
        if let Some(i) = self.active.filter(|i| *i < self.results.len()) {
            if let Some((_, input)) = self.renaming.as_ref().filter(|(r, _)| *r == i) {
                strip = strip.child(div().w(px(220.)).child(Input::new(input).small()));
            } else {
                let pinned = self.results[i].pinned;
                if matches!(self.results[i].body, ResultBody::Rows { .. }) {
                    strip = strip.child(
                        ui::icon_button(
                            "result-compare",
                            IconName::GitCompare,
                            t!("query-compare"),
                        )
                        .disabled(self.compare_candidates(i).is_empty())
                        .on_click(cx.listener(move |this, _, w, cx| this.open_compare(i, w, cx))),
                    );
                }
                strip = strip
                    .child(
                        ui::icon_button(
                            "result-pin",
                            if pinned {
                                IconName::PinOff
                            } else {
                                IconName::Pin
                            },
                            if pinned {
                                t!("query-unpin")
                            } else {
                                t!("query-pin")
                            },
                        )
                        .selected(pinned)
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_pin(i, cx))),
                    )
                    .child(
                        ui::icon_button("result-rename", IconName::Pencil, t!("query-rename"))
                            .on_click(
                                cx.listener(move |this, _, w, cx| this.start_rename(i, w, cx)),
                            ),
                    )
                    .child(
                        ui::icon_button(
                            "result-close-others",
                            IconName::ListX,
                            t!("query-close-others"),
                        )
                        .with_variant(crate::ui::destructive(cx))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.close_other_results(i, cx)),
                        ),
                    )
                    .child(
                        ui::icon_button("result-close", IconName::X, t!("query-close-result"))
                            .with_variant(crate::ui::destructive(cx))
                            .on_click(
                                cx.listener(move |this, _, w, cx| this.close_result(i, w, cx)),
                            ),
                    );
            }
        } else if self.panel == editing::Panel::Output {
            strip = strip.child(
                ui::icon_button("output-clear", IconName::Eraser, t!("query-clear-output"))
                    .disabled(self.messages.is_empty())
                    .with_variant(crate::ui::destructive(cx))
                    .on_click(cx.listener(|this, _, _, cx| this.clear_output(cx))),
            );
        }

        let body: gpui_kit::AnyElement = match self.active.and_then(|i| self.results.get(i)) {
            None if self.panel == editing::Panel::Problems => self.render_problems(cx),
            None if self.panel == editing::Panel::Structure => self.render_structure(cx),
            None if self.panel == editing::Panel::Plan => self.render_plan(cx),
            None => v_flex()
                .id("messages")
                .overflow_y_scroll()
                .size_full()
                .p_2()
                .gap_1()
                .children(self.messages.iter().enumerate().map(|(i, m)| {
                    let line = h_flex()
                        .id(("output-line", i))
                        .gap_2()
                        .child(Label::new(m.time.clone()).text_color(muted))
                        .child(Label::new(m.text.clone()).text_color(if m.error {
                            danger
                        } else {
                            muted
                        }));
                    match m.source.clone() {
                        Some(src) => line
                            .cursor_pointer()
                            .on_click(
                                cx.listener(move |this, _, w, cx| this.jump_to_source(&src, w, cx)),
                            )
                            .into_any_element(),
                        None => line.into_any_element(),
                    }
                }))
                .into_any_element(),
            Some(r) => match &r.body {
                ResultBody::Rows {
                    table,
                    aggregates,
                    truncated,
                    rows,
                    chart,
                    show_chart,
                    mappable,
                    geo,
                    show_geo,
                    ..
                } => {
                    let chart = chart.as_ref().filter(|_| *show_chart);
                    let geo = geo.as_ref().filter(|_| *show_geo);
                    let mut body = div()
                        .flex_1()
                        .relative()
                        .child(DataTable::new(table).stripe(true));
                    if let Some(chart) = chart {
                        body = div().flex_1().min_h_0().child(chart.clone());
                    } else if let Some(geo) = geo {
                        body = div().flex_1().min_h_0().child(
                            h_flex()
                                .size_full()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .h_full()
                                        .border_r_1()
                                        .border_color(border)
                                        .child(geo.clone()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .h_full()
                                        .relative()
                                        .child(DataTable::new(table).stripe(true)),
                                ),
                        );
                    } else if let Some(alt) = self.active_alt() {
                        body = div().flex_1().min_h_0().child(alt.clone());
                    }
                    if *rows == 0 && chart.is_none() && geo.is_none() {
                        body = body.child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(ui::caption(t!("query-no-rows"), cx)),
                        );
                    }
                    let mut v = v_flex()
                        .size_full()
                        .children(self.render_edit_banner(self.active.unwrap_or_default(), cx));
                    if let Some((_, bar, _)) = self
                        .quick
                        .as_ref()
                        .filter(|(t, ..)| Some(*t) == self.active)
                    {
                        v = v.child(bar.clone());
                    }
                    let filters: Vec<String> = table
                        .read(cx)
                        .delegate()
                        .value_filters()
                        .map(saveslot_core::ValueFilter::label)
                        .collect();
                    if !filters.is_empty() {
                        let tab = self.active.unwrap_or_default();
                        let mut chips = h_flex()
                            .flex_wrap()
                            .gap(ui::space::XS)
                            .px(ui::space::SM)
                            .py(ui::space::XS)
                            .child(
                                div()
                                    .text_size(ui::text::SM)
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t!("data-value-filters")),
                            );
                        for (i, label) in filters.into_iter().enumerate() {
                            chips = chips.child(
                                Button::new(("result-value-filter", i))
                                    .xsmall()
                                    .outline()
                                    .label(label)
                                    .icon(Icon::new(IconName::Close).text_color(cx.theme().danger))
                                    .tooltip(t!("data-remove-value-filter"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.change_result_filters(tab, cx, |d| {
                                            d.remove_value_filter(i)
                                        })
                                    })),
                            );
                        }
                        v = v.child(chips);
                    }
                    v = v.child(body).child(aggregates.clone());
                    let rows_text = t!(
                        "query-rows",
                        count = *rows,
                        shown = saveslot_core::group_digits(*rows as i64)
                    );
                    let time = t!("query-millis", ms = r.elapsed.as_millis() as u64);
                    let ix = self.active.unwrap_or(0);
                    v =
                        v.child(
                            h_flex()
                                .flex_shrink_0()
                                .gap(ui::space::SM)
                                .px(ui::space::MD)
                                .h(ui::FOOTER_HEIGHT)
                                .border_t_1()
                                .border_color(border)
                                .bg(cx.theme().tab_bar)
                                .text_size(ui::text::SM)
                                .text_color(muted)
                                .child(rows_text)
                                .child(Icon::new(IconName::Clock).size_3())
                                .child(time)
                                .children(truncated.then(|| {
                                    h_flex()
                                        .gap(ui::space::XS)
                                        .text_color(cx.theme().warning)
                                        .child(Icon::new(IconName::TriangleAlert).size_3())
                                        .child(t!("query-truncated"))
                                }))
                                .child(ui::spacer())
                                .child(view_switcher(
                                    // No grid view is current while the chart or map is shown.
                                    (chart.is_none() && geo.is_none())
                                        .then(|| self.result_view(cx)),
                                    {
                                        let this = cx.entity().downgrade();
                                        move |v, w, cx| {
                                            let _ = this
                                                .update(cx, |q, cx| q.show_result_view(v, w, cx));
                                        }
                                    },
                                ))
                                .child(
                                    Button::new("result-chart")
                                        .xsmall()
                                        .ghost()
                                        .icon(IconName::ChartLine)
                                        .label(t!("view-chart"))
                                        .selected(chart.is_some())
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            this.show_result_chart(ix, w, cx)
                                        })),
                                )
                                .when(*mappable, |el| {
                                    el.child(
                                        Button::new("result-map")
                                            .xsmall()
                                            .ghost()
                                            .icon(IconName::Map)
                                            .label(t!("view-map"))
                                            .selected(geo.is_some())
                                            .on_click(cx.listener(move |this, _, w, cx| {
                                                this.show_result_map(ix, w, cx)
                                            })),
                                    )
                                })
                                .child(
                                    ui::icon_button(
                                        "copy-csv",
                                        IconName::FileSpreadsheet,
                                        t!("query-copy-csv"),
                                    )
                                    .xsmall()
                                    .on_click(cx.listener(
                                        move |this, _, w, cx| {
                                            this.copy_result_as(ix, ExportFormat::Csv, w, cx)
                                        },
                                    )),
                                )
                                .child(
                                    ui::icon_button(
                                        "copy-json",
                                        IconName::FileBraces,
                                        t!("query-copy-json"),
                                    )
                                    .xsmall()
                                    .on_click(cx.listener(
                                        move |this, _, w, cx| {
                                            this.copy_result_as(ix, ExportFormat::Json, w, cx)
                                        },
                                    )),
                                )
                                .child(
                                    ui::icon_button(
                                        "export-result",
                                        IconName::Download,
                                        t!("query-export"),
                                    )
                                    .xsmall()
                                    .on_click(cx.listener(
                                        move |this, _, w, cx| this.export_result(ix, w, cx),
                                    )),
                                )
                                .child(
                                    ui::icon_button(
                                        "copy-result-to",
                                        IconName::Copy,
                                        "Copy to a table…",
                                    )
                                    .xsmall()
                                    .on_click(cx.listener(
                                        move |this, _, w, cx| this.copy_result_to(ix, w, cx),
                                    )),
                                ),
                        );
                    v.into_any_element()
                }
                ResultBody::Diff { view } => view.clone().into_any_element(),
                ResultBody::Command {
                    tag,
                    rows_affected,
                    rolled_back,
                } => {
                    let ms = r.elapsed.as_millis();
                    let (outcome, color) = if *rolled_back {
                        (
                            format!(
                                "Rolled back: nothing was changed. {rows_affected} row(s) would be \
                                 affected · {ms} ms"
                            ),
                            cx.theme().warning,
                        )
                    } else {
                        (format!("{rows_affected} row(s) affected · {ms} ms"), muted)
                    };
                    v_flex()
                        .p_4()
                        .gap_1()
                        .child(Label::new(tag.clone()))
                        .child(Label::new(outcome).text_color(color))
                        .into_any_element()
                }
                ResultBody::Error { error, stmt_start } => {
                    let (e1, e2, start) = (error.clone(), error.clone(), *stmt_start);
                    let mut v = v_flex()
                        .id("error-panel")
                        .overflow_y_scroll()
                        .size_full()
                        .p_3()
                        .gap_1();
                    v = v.child(
                        h_flex()
                            .gap_2()
                            .items_start()
                            .child(Icon::new(IconName::TriangleAlert).text_color(danger))
                            .child(
                                div()
                                    // A long message wraps instead of running off the edge.
                                    .flex_1()
                                    .min_w_0()
                                    .debug_selector(|| "error-message".into())
                                    .child(Label::new(error.message.clone()).text_color(danger)),
                            ),
                    );
                    v = v.child(
                        Label::new(format!("SQLSTATE {} · {}", error.sqlstate, error.severity))
                            .text_color(muted),
                    );
                    for (label, val) in [
                        ("Detail", &error.detail),
                        ("Hint", &error.hint),
                        ("Where", &error.context),
                    ] {
                        if let Some(val) = val {
                            v = v.child(Label::new(format!("{label}: {val}")).id(label));
                        }
                    }
                    if error.sqlstate == "40001" {
                        v = v.child(Label::new("CockroachDB asks you to retry the transaction (SaveSlot does not retry user transactions).").text_color(muted));
                    }
                    if let Some(p) = error.position {
                        let doc = self.text(cx);
                        let (line, col) = saveslot_core::sql::byte_to_line_col(
                            &doc,
                            error_offset_in_document(&doc, start, p),
                        );
                        v = v.child(
                            Label::new(format!("Line {}, column {}", line + 1, col + 1))
                                .text_color(muted),
                        );
                    }
                    v.child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("copy-error")
                                    .small()
                                    .label("Copy error")
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| this.copy_error(&e1, cx)),
                                    ),
                            )
                            .child(
                                Button::new("goto-error")
                                    .small()
                                    .primary()
                                    .label("Go to position")
                                    .disabled(error.position.is_none())
                                    .on_click(cx.listener(move |this, _, w, cx| {
                                        this.go_to_error(&e2, start, w, cx)
                                    })),
                            ),
                    )
                    .into_any_element()
                }
            },
        };
        let results = v_flex()
            .id("query-results")
            .key_context(CTX_DATA_GRID)
            .size_full()
            .on_action(cx.listener(|this, _: &CopySelection, w, cx| this.copy_selected_cell(w, cx)))
            .on_action(cx.listener(|this, _: &InspectCell, w, cx| this.inspect_cell(w, cx)))
            .on_action(cx.listener(|this, _: &EditCell, w, cx| this.edit_result_cell(w, cx)))
            .on_action(cx.listener(|this, _: &SetNull, w, cx| this.set_result_null(w, cx)))
            .on_action(cx.listener(|this, _: &RevertCell, w, cx| this.revert_result_cell(w, cx)))
            .on_action(cx.listener(|this, _: &DeleteRow, w, cx| this.delete_result_row(w, cx)))
            .on_action(
                cx.listener(|this, _: &ExtendUp, _, cx| this.extend_result_selection((-1, 0), cx)),
            )
            .on_action(
                cx.listener(|this, _: &ExtendDown, _, cx| this.extend_result_selection((1, 0), cx)),
            )
            .on_action(
                cx.listener(|this, _: &ExtendLeft, _, cx| {
                    this.extend_result_selection((0, -1), cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &ExtendRight, _, cx| {
                    this.extend_result_selection((0, 1), cx)
                }),
            )
            .on_action(cx.listener(|this, _: &FilterEqual, _, cx| {
                this.filter_result_by_value(saveslot_core::ValueOp::Eq, cx)
            }))
            .on_action(cx.listener(|this, _: &FilterNotEqual, _, cx| {
                this.filter_result_by_value(saveslot_core::ValueOp::NotEq, cx)
            }))
            .on_action(cx.listener(|this, _: &FilterLess, _, cx| {
                this.filter_result_by_value(saveslot_core::ValueOp::Lt, cx)
            }))
            .on_action(cx.listener(|this, _: &FilterGreater, _, cx| {
                this.filter_result_by_value(saveslot_core::ValueOp::Gt, cx)
            }))
            .on_action(cx.listener(|this, _: &FilterStartsWith, _, cx| {
                this.filter_result_by_value(saveslot_core::ValueOp::StartsWith, cx)
            }))
            .on_action(cx.listener(|this, _: &FilterIsNull, _, cx| {
                this.filter_result_by_value(saveslot_core::ValueOp::IsNull, cx)
            }))
            .on_action(cx.listener(|this, _: &FilterIsNotNull, _, cx| {
                this.filter_result_by_value(saveslot_core::ValueOp::IsNotNull, cx)
            }))
            .on_action(
                cx.listener(|this, _: &FilterColumn, w, cx| this.open_result_quick_filter(w, cx)),
            )
            .on_action(cx.listener(|this, _: &ClearValueFilters, _, cx| {
                if let Some((tab, _, _)) = this.selected_cell {
                    this.change_result_filters(tab, cx, ResultSetDelegate::clear_value_filters);
                }
            }))
            .child(strip)
            .child(div().flex_1().child(body));

        let split = cx
            .global::<AppState>()
            .settings
            .state
            .query_split
            .unwrap_or(0.45)
            .clamp(0.15, 0.85);
        // The editor's own font settings ride on top of the theme's monospace defaults.
        let (ed, ui_percent) = {
            let u = &cx.global::<AppState>().settings.user;
            (u.editor.clone(), u.general.ui_font_percent)
        };
        let mut editor = Editor::new(&self.editor)
            .h(gpui_kit::relative(1.))
            .bordered(false)
            .text_size(px(ed.font_size as f32 * ui_percent as f32 / 100.0))
            .line_height(gpui_kit::relative(ed.line_height_percent as f32 / 100.0));
        if !ed.font_family.is_empty() {
            editor = editor.font_family(ed.font_family.clone());
        }
        if !ed.ligatures {
            editor = editor.font_features(gpui_kit::FontFeatures::disable_ligatures());
        }
        let editor_panel = v_flex()
            .size_full()
            .child(div().flex_1().child(editor))
            .children(self.render_hint(cx));
        let main = v_resizable("query-split")
            .with_state(&self.split_state)
            .child(
                resizable_panel()
                    .size(px(300. * split / (1. - split).max(0.15)))
                    .child(editor_panel),
            )
            .child(resizable_panel().child(results));

        // ---- history panel
        let mut root = h_flex().size_full().child(
            v_flex()
                .flex_1()
                .size_full()
                .child(toolbar)
                .children(self.file_banner(cx))
                .child(div().flex_1().child(main)),
        );
        if self.show_history {
            root = root.child(self.render_history(cx));
        }

        v_flex()
            .id(("query-tab", self.tab_id))
            .key_context(CTX_SQL_EDITOR)
            .size_full()
            .on_action(cx.listener(|this, _: &SaveFile, w, cx| this.save_file(w, cx)))
            .on_action(cx.listener(|this, _: &ShowFileHistory, _, cx| this.show_history(cx)))
            .on_action(
                cx.listener(|this, _: &CompareWithHead, window, cx| {
                    this.diff_with_head(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &ToggleBookmark, _, cx| this.toggle_bookmark(cx)))
            .on_action(cx.listener(|this, _: &ToggleMnemonicBookmark, window, cx| {
                this.ask_mnemonic(window, cx)
            }))
            .on_action(cx.listener(|this, _: &SaveFileAs, w, cx| this.save_file_as(w, cx)))
            .on_action(
                cx.listener(|this, _: &RunStatement, w, cx| this.run(RunScope::Statement, w, cx)),
            )
            .on_action(cx.listener(|this, _: &RunAll, w, cx| this.run(RunScope::All, w, cx)))
            .on_action(cx.listener(|this, _: &RunInnerQuery, w, cx| this.run_inner_query(w, cx)))
            .on_action(
                cx.listener(|this, _: &DryRun, w, cx| this.dry_run(RunScope::Statement, w, cx)),
            )
            .on_action(cx.listener(|this, _: &ExpandTemplate, w, cx| {
                // Not a template: the key does what it did before (indent).
                if !this.expand_template(w, cx) {
                    w.dispatch_action(Box::new(gpui_kit::component::input::IndentInline), cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Explain, w, cx| this.explain(false, w, cx)))
            .on_action(cx.listener(|this, _: &ExplainAnalyze, w, cx| this.explain(true, w, cx)))
            .on_action(cx.listener(|this, _: &CancelQuery, w, cx| {
                if this.is_running() {
                    this.cancel(w, cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &CommitTransaction, w, cx| this.commit(w, cx)))
            .on_action(cx.listener(|this, _: &RollbackTransaction, w, cx| this.rollback(w, cx)))
            .on_action(cx.listener(|this, _: &FormatSql, w, cx| this.format_sql(w, cx)))
            .on_action(cx.listener(|this, _: &ExtendSelection, _, cx| this.extend_selection(cx)))
            .on_action(cx.listener(|this, _: &ShrinkSelection, _, cx| this.shrink_selection(cx)))
            .on_action(
                cx.listener(|this, _: &ToggleLineComment, w, cx| this.toggle_line_comment(w, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ToggleBlockComment, w, cx| this.toggle_block_comment(w, cx)),
            )
            .on_action(cx.listener(|this, _: &DuplicateLine, w, cx| this.duplicate_line(w, cx)))
            .on_action(
                cx.listener(|this, _: &MoveStatementUp, w, cx| this.move_statement(true, w, cx)),
            )
            .on_action(
                cx.listener(|this, _: &MoveStatementDown, w, cx| this.move_statement(false, w, cx)),
            )
            .on_action(cx.listener(|this, _: &JoinLines, w, cx| this.join_lines(w, cx)))
            .on_action(cx.listener(|this, _: &ToggleCase, w, cx| {
                this.convert_case(saveslot_lang::CaseMode::Toggle, w, cx)
            }))
            .on_action(cx.listener(|this, _: &ToUpperCase, w, cx| {
                this.convert_case(saveslot_lang::CaseMode::Upper, w, cx)
            }))
            .on_action(cx.listener(|this, _: &ToLowerCase, w, cx| {
                this.convert_case(saveslot_lang::CaseMode::Lower, w, cx)
            }))
            .on_action(
                cx.listener(|this, _: &GoToDeclaration, w, cx| this.go_to_declaration(w, cx)),
            )
            .on_action(cx.listener(|this, _: &FoldAll, _, cx| this.fold_all(cx)))
            .on_action(cx.listener(|this, _: &UnfoldAll, _, cx| this.unfold_all(cx)))
            .on_action(
                cx.listener(|this, _: &ShowDocumentation, w, cx| this.quick_documentation(w, cx)),
            )
            .on_action(
                cx.listener(|this, _: &TriggerCompletion, w, cx| this.trigger_completion(w, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ShowCodeActions, w, cx| this.show_code_actions(w, cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleQueryHistory, _, cx| {
                this.show_history = !this.show_history;
                cx.notify();
            }))
            .child(root)
    }
}

impl QueryTab {
    fn render_history(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let entries = Arc::new(self.history_entries(cx));
        let view = cx.entity();
        let n = entries.len();
        let list = uniform_list("history-list", n, {
            let entries = entries.clone();
            move |range, _, cx| {
                range
                    .map(|i| {
                        let e = entries[i].clone();
                        let (v1, sql1, sql2, db2) = (
                            view.clone(),
                            e.sql.clone(),
                            e.sql.clone(),
                            e.database.clone(),
                        );
                        let icon = match e.outcome.as_str() {
                            "ok" => IconName::Check,
                            "cancelled" => IconName::CircleStop,
                            _ => IconName::TriangleAlert,
                        };
                        let theme = cx.theme();
                        let icon_color = if e.outcome == "error" {
                            danger
                        } else {
                            theme.muted_foreground
                        };
                        v_flex()
                            .id(("hist", i))
                            .px_2()
                            .py_1()
                            .border_b_1()
                            .border_color(theme.border)
                            .cursor_pointer()
                            .child(
                                h_flex()
                                    .gap_1()
                                    .child(Icon::new(icon).size_3().text_color(icon_color))
                                    .child(
                                        Label::new(format_unix_utc(e.ts))
                                            .text_color(theme.muted_foreground)
                                            .text_size(px(11.)),
                                    )
                                    .child(
                                        Label::new(e.database.clone())
                                            .text_color(theme.muted_foreground)
                                            .text_size(px(11.)),
                                    ),
                            )
                            .child(div().truncate().child(e.first_line().to_owned()))
                            .on_click(move |ev: &ClickEvent, window, cx| {
                                if ev.click_count() >= 2 {
                                    let (sql, db) = (sql2.clone(), db2.clone());
                                    v1.update(cx, |_, cx| {
                                        cx.emit(QueryEvent::OpenInNewTab { database: db, sql })
                                    });
                                } else {
                                    let sql = sql1.clone();
                                    v1.update(cx, |this, cx| this.insert_history(sql, window, cx));
                                }
                            })
                    })
                    .collect::<Vec<_>>()
            }
        })
        .track_scroll(&self.history_scroll)
        .flex_1();
        v_flex()
            .w(px(300.))
            .h_full()
            .border_l_1()
            .border_color(border)
            .child(
                h_flex()
                    .gap_1()
                    .p_2()
                    .border_b_1()
                    .border_color(border)
                    .child(div().flex_1().child(Input::new(&self.history_query)))
                    .child(
                        Button::new("hist-profile")
                            .small()
                            .label(if self.history_this_profile {
                                "This profile"
                            } else {
                                "All"
                            })
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.history_this_profile = !this.history_this_profile;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("hist-outcome")
                            .small()
                            .ghost()
                            .label(match self.history_outcome {
                                None => "Any result",
                                Some("ok") => "Succeeded",
                                Some("error") => "Failed",
                                Some(_) => "Cancelled",
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.history_outcome = match this.history_outcome {
                                    None => Some("ok"),
                                    Some("ok") => Some("error"),
                                    Some("error") => Some("cancelled"),
                                    Some(_) => None,
                                };
                                cx.notify();
                            })),
                    ),
            )
            .child(if n == 0 {
                div()
                    .p_3()
                    .child(Label::new("No history yet.").text_color(muted))
                    .into_any_element()
            } else {
                list.into_any_element()
            })
    }
}
