//! Explorer sidebar: filterable tree of the data source's databases → schemas → kind groups →
//! objects → children, built from the object model (ADR-019).
//!
//! The tree is a flat list of [`ExplorerRow`]s (built by `saveslot_model::build_data_source`)
//! rendered with a virtualised `uniform_list`: the documented fallback to GPUI Kit's `Tree`, because
//! we need lazy-load hooks, badges and per-row context menus, and a flat model keeps expansion
//! state stable across refreshes. Opening a database loads its model (the local cache first, then
//! the server); the sidebar never queries the server itself.

use saveslot_core::keymap::Area;
use saveslot_core::timing::ActionTag;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Icon, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, ClickEvent, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    Focusable, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels,
    Render, ScrollStrategy, StatefulInteractiveElement as _, Styled as _, Subscription,
    UniformListScrollHandle, Window, canvas, div, px, uniform_list,
};
use saveslot_core::{Capabilities, RelationRef, dialect_for, format_size, group_digits};
use saveslot_model::{
    Badge, ConstraintKind, DbState, ExplorerOptions, ExplorerRow, Group, Level, NodeKind, ObjectId,
    ObjectKind, QuickDoc, Section, SortBy, build_data_source, database_id, group_node_id,
    object_node_id, relation_kind_of, schema_node_id,
};

use crate::actions::*;
use crate::engine_icon::EngineIcon;
use crate::i18n::t;
use crate::keymap::{CTX_SIDEBAR, Keymap, with_keys};
use crate::object_dialog::ObjectTarget;
use crate::profile_connections::{ModelPhase, ProfileConnections};
use crate::state::AppState;
use crate::tabs::SubView;
use crate::theme::Shade;
use crate::ui;
use saveslot_schema::DraftKind;

/// An object of the model, named the way tabs and the source view need it.
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectRef {
    pub database: String,
    pub schema: String,
    pub name: String,
    pub kind: ObjectKind,
    pub id: ObjectId,
}

pub enum SidebarEvent {
    /// Go to the statement that made `object`, or its index `part`: for the rows under an object
    /// that open nothing on a server.
    OpenPlace {
        object: ObjectRef,
        part: Option<String>,
    },
    CompareSchema {
        database: String,
        schema: String,
    },
    /// An ER diagram of a schema, or of `table` and the tables related to it.
    ShowDiagram {
        database: String,
        schema: String,
        table: Option<String>,
    },
    /// The virtual keys and columns of a table or view.
    VirtualKeys(ObjectRef),
    /// Keep the schema's model as it is now.
    SaveSnapshot {
        database: String,
        schema: String,
    },
    /// Open the SQL generator for a schema, with one object or all of them chosen.
    GenerateSql {
        database: String,
        schema: String,
        only: Option<(ObjectKind, String)>,
    },
    /// Make or change something with an object dialog.
    Dialog(ObjectTarget),
    /// Open a function, procedure, trigger or rule in its editor.
    EditRoutine(ObjectRef),
    /// Start a new one in `schema`; `table` for a trigger or rule.
    NewRoutine {
        database: String,
        schema: String,
        kind: ObjectKind,
        table: Option<String>,
    },
    Open {
        target: RelationRef,
        sub: SubView,
    },
    /// `SELECT * …` in a new query tab (wired in Phase 4).
    SelectStar(RelationRef),
    /// Export the whole table or view.
    Export(RelationRef),
    /// Export the tables of a schema, each to its own file.
    ExportTables {
        database: String,
        schema: String,
        tables: Vec<RelationRef>,
    },
    /// Copy tables or a result to another connection, schema or table; `target` is a
    /// `(database, schema)` of this connection to preselect (a table dropped on a schema).
    Copy {
        database: String,
        source: crate::copy_dialog::CopySource,
        target: Option<(String, String)>,
    },
    /// Run a SQL file on `database`.
    RunScript {
        database: String,
    },
    /// Fill a table with generated test rows.
    GenerateTestData(RelationRef),
    Maintenance(crate::maintenance_dialog::Origin),
    /// Add or remove a bookmark on an object.
    Bookmark(ObjectRef),
    FindUsages {
        database: String,
        schema: String,
        target: saveslot_lang::UsageTarget,
        label: String,
    },
    EditGrants {
        database: String,
        schema: String,
        name: Option<String>,
    },
    ClusterJob(RelationRef),
    /// Search the data of `database` (all schemas, or `schema`).
    SearchData {
        database: String,
        schema: Option<String>,
    },
    /// Dump (back up) `database`, or only `schema` of it; or restore into it.
    Dump {
        database: String,
        schema: Option<String>,
        restore: bool,
    },
    /// Import a file into `table`, or into a new table of `schema` when `None`.
    Import {
        database: String,
        schema: String,
        table: Option<RelationRef>,
    },
    /// Open the object's source (DDL) in a read-only tab.
    ShowSource(ObjectRef),
    /// Put the object's DDL on the clipboard.
    CopyDdl(ObjectRef),
    /// "New table…".
    Table(crate::table_dialog::TableTarget),
    /// "Modify table…": the table's Structure tab, as a form.
    ModifyTable(RelationRef),
    /// Open the "Depends on" / "Used by" view of the object.
    ShowDependencies(ObjectRef),
    /// Edit the object's comment (`current` is the text it has now).
    EditComment {
        object: ObjectRef,
        /// Set to comment on one column of `object`.
        column: Option<String>,
        current: String,
    },
    /// Drop the object, after showing what depends on it.
    Drop(ObjectRef),
    /// Open the server's job list of a database.
    OpenAdmin {
        database: String,
        view: saveslot_model::AdminView,
    },
    OpenJobs {
        database: String,
    },
}

impl SidebarEvent {
    /// Whether the main window needs a server to act on it. There is no `_` arm, so an event added
    /// later has to be decided here.
    pub fn needs_server(&self) -> bool {
        match self {
            // These open a file or work on the structure SaveSlot has read.
            Self::OpenPlace { .. }
            | Self::CompareSchema { .. }
            | Self::ShowDiagram { .. }
            | Self::VirtualKeys(_)
            | Self::SaveSnapshot { .. }
            | Self::GenerateSql { .. }
            | Self::Open { .. }
            | Self::Bookmark(_)
            | Self::FindUsages { .. }
            | Self::ShowSource(_)
            | Self::CopyDdl(_)
            | Self::ShowDependencies(_) => false,
            Self::Dialog(_)
            | Self::EditRoutine(_)
            | Self::NewRoutine { .. }
            | Self::SelectStar(_)
            | Self::Export(_)
            | Self::ExportTables { .. }
            | Self::Copy { .. }
            | Self::RunScript { .. }
            | Self::GenerateTestData(_)
            | Self::Maintenance(_)
            | Self::EditGrants { .. }
            | Self::ClusterJob(_)
            | Self::SearchData { .. }
            | Self::Dump { .. }
            | Self::Import { .. }
            | Self::Table(_)
            | Self::ModifyTable(_)
            | Self::EditComment { .. }
            | Self::Drop(_)
            | Self::OpenAdmin { .. }
            | Self::OpenJobs { .. } => true,
        }
    }
}

impl EventEmitter<SidebarEvent> for SchemaSidebar {}

pub struct SchemaSidebar {
    pub conns: Entity<ProfileConnections>,
    pub expanded: HashSet<String>,
    /// Databases whose default schema was opened once their model arrived.
    auto_opened: HashSet<String>,
    pub selected: Option<String>,
    pub rows: Rc<Vec<ExplorerRow>>,
    /// "Show system objects": system databases and schemas inline, extension members listed.
    pub show_system: bool,
    pub hide_empty_groups: bool,
    pub sort: SortBy,
    pub favorites: HashSet<ObjectId>,
    /// List every database of the server, not only the current one (saved per profile).
    pub all_databases: bool,
    /// Quick documentation of the selected object (`Ctrl+Q`).
    quick: Option<QuickPanel>,
    filter: Entity<InputState>,
    filter_width: Option<Pixels>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

/// Of the filter's box, what its icon and padding take.
const FILTER_EDGES: f32 = 34.;

/// The longest hint that fits in the filter's box, which is as wide as `box_width` says: a narrow
/// explorer would cut a longer one off inside a word.
fn filter_placeholder(box_width: Option<Pixels>, window: &Window, cx: &App) -> String {
    let label = t!("sidebar-filter-placeholder");
    let full = with_keys(label.clone(), "FocusSidebarFilter", Area::MainWindow, cx);
    let Some(room) = box_width.map(|w| w - px(FILTER_EDGES)) else {
        return full;
    };
    let fits = |text: &String| ui::text_width(text, ui::text::MD, window, cx) <= room;
    [full, label]
        .into_iter()
        .find(fits)
        .unwrap_or_else(|| t!("sidebar-filter-short"))
}

impl SchemaSidebar {
    #[cfg(test)]
    pub(crate) fn filter_for_test(&self) -> Entity<InputState> {
        self.filter.clone()
    }

    pub fn new(
        conns: Entity<ProfileConnections>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let hint = filter_placeholder(None, window, cx);
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        let s3 = cx.observe_global_in::<Keymap>(window, Self::show_filter_hint);
        let s1 = cx.subscribe(&filter, |this: &mut Self, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                this.rebuild(cx);
            }
        });
        let s2 = cx.observe(&conns, |this, _, cx| this.rebuild(cx));
        let favorites = load_favorites(&conns, cx);
        let all_databases = load_flag(&conns, "alldbs", cx);
        let mut this = Self {
            conns,
            expanded: HashSet::new(),
            auto_opened: HashSet::new(),
            selected: None,
            rows: Rc::new(Vec::new()),
            show_system: false,
            hide_empty_groups: true,
            sort: SortBy::Name,
            favorites,
            all_databases,
            quick: None,
            filter,
            filter_width: None,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            _subs: vec![s1, s2, s3],
        };
        this.bootstrap(cx);
        this
    }

    fn show_filter_hint(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = filter_placeholder(self.filter_width, window, cx);
        self.filter
            .update(cx, |f, cx| f.set_placeholder(text, window, cx));
    }

    /// Follows the width of the filter's box, which only the layout knows.
    fn watch_filter_width(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let this = cx.weak_entity();
        canvas(
            move |bounds, window, cx| {
                this.update(cx, |this, cx| {
                    if this.filter_width != Some(bounds.size.width) {
                        this.filter_width = Some(bounds.size.width);
                        this.show_filter_hint(window, cx);
                    }
                })
                .ok();
            },
            |_, (), _, _| (),
        )
        .absolute()
        .size_full()
    }

    /// Initial state: the default database expanded and its model loading; the first group of its
    /// default schema opens once the model is there.
    fn bootstrap(&mut self, cx: &mut Context<Self>) {
        let db = self.conns.read(cx).primary_database();
        self.expanded.insert(database_id(&db));
        self.conns.update(cx, |c, cx| {
            c.load_databases(false, cx);
            c.load_model(&db, false, cx);
        });
        self.rebuild(cx);
    }

    #[cfg(test)]
    pub fn set_filter(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let t = text.to_owned();
        self.filter.update(cx, |s, cx| s.set_value(t, window, cx));
        self.rebuild(cx);
    }

    pub fn filter_text(&self, cx: &App) -> String {
        self.filter.read(cx).value().to_string()
    }

    /// Recompute the visible rows; also starts loading expanded databases that have no model yet.
    pub fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.load_expanded(cx);
        self.open_default_schemas(cx);
        let filter = self.filter_text(cx);
        let mut rows = {
            let c = self.conns.read(cx);
            let pinned = c.primary_database();
            let shown = c.database_label(&pinned);
            let dialect = dialect_for(c.session.info().engine);
            let mut states: HashMap<String, DbState<'_>> = HashMap::new();
            for (name, m) in &c.models {
                let state = match (&m.phase, m.model.as_deref(), m.index.as_deref()) {
                    (ModelPhase::Ready, Some(model), Some(index)) => {
                        DbState::Ready { model, index }
                    }
                    (ModelPhase::Failed(e), ..) => DbState::Failed(e.clone()),
                    (ModelPhase::Loading, ..) => DbState::Loading(m.progress.clone()),
                    _ => DbState::Unloaded,
                };
                states.insert(name.clone(), state);
            }
            build_data_source(
                &c.cache.databases,
                &states,
                dialect,
                &ExplorerOptions {
                    expanded: &self.expanded,
                    filter: &filter,
                    show_system: self.show_system,
                    hide_empty_groups: self.hide_empty_groups,
                    sort: self.sort,
                    favorites: &self.favorites,
                    all_databases: self.all_databases,
                    renamed: Some((&pinned, &shown)),
                    jobs: c.session.info().capabilities.contains(Capabilities::JOBS),
                    admin: {
                        let caps = c.session.info().capabilities;
                        saveslot_model::AdminView::ALL
                            .into_iter()
                            .filter(|v| admin_offered(caps, *v))
                            .collect()
                    },
                },
                Some(&pinned),
            )
        };
        // A refresh in the background shows its progress on the database row.
        {
            let c = self.conns.read(cx);
            for r in rows.iter_mut().filter(|r| r.kind == NodeKind::Database) {
                if let Some(p) = r
                    .database
                    .as_ref()
                    .and_then(|d| c.models.get(d))
                    .and_then(|m| m.progress.clone())
                    && r.detail.is_none()
                {
                    r.detail = Some(p);
                }
            }
        }
        {
            let c = self.conns.read(cx);
            for r in rows
                .iter_mut()
                .filter(|r| matches!(r.kind, NodeKind::Schema { .. }))
            {
                if let Some(l) = r
                    .database
                    .as_ref()
                    .and_then(|d| c.schema_level(d, &r.label))
                {
                    let base = r
                        .detail
                        .take()
                        .map(|d| format!("{d} · "))
                        .unwrap_or_default();
                    r.detail = Some(format!("{base}{}", l.label().to_lowercase()));
                }
            }
        }
        rows.extend(self.no_objects_in_files(&filter, cx));
        self.rows = Rc::new(rows);
        cx.notify();
    }

    /// Says under a DDL folder's database that its files define nothing, and how much of them
    /// could not be read.
    fn no_objects_in_files(&self, filter: &str, cx: &App) -> Option<ExplorerRow> {
        let c = self.conns.read(cx);
        let database = c.primary_database();
        let id = database_id(&database);
        let state = c.models.get(&database)?;
        let model = state.model.as_deref()?;
        let empty = model.shared.is_empty() && model.schemas.iter().all(|s| s.objects.is_empty());
        if c.runs_statements()
            || !empty
            || state.phase != ModelPhase::Ready
            || !filter.trim().is_empty()
            || !self.expanded.contains(&id)
        {
            return None;
        }
        let unread = c.unread_count();
        Some(ExplorerRow {
            id: format!("{id}/no-objects"),
            depth: 1,
            kind: NodeKind::Hint,
            label: t!("ddl-folder-empty"),
            detail: (unread > 0).then(|| t!("ddl-folder-unread", count = unread)),
            badges: Vec::new(),
            expanded: None,
            highlight: Vec::new(),
            object: None,
            database: Some(database),
            schema: None,
            favorite: false,
            lock: false,
        })
    }

    /// The first time an expanded database has its model, open its default schema and that
    /// schema's tables, so the explorer is not a column of closed nodes.
    fn open_default_schemas(&mut self, cx: &mut Context<Self>) {
        let mut open = Vec::new();
        {
            let c = self.conns.read(cx);
            for (name, m) in &c.models {
                let (Some(model), ModelPhase::Ready) = (m.model.as_deref(), &m.phase) else {
                    continue;
                };
                if !self.expanded.contains(&database_id(name)) || self.auto_opened.contains(name) {
                    continue;
                }
                let schema = ["public", "main"]
                    .iter()
                    .find_map(|n| model.schemas.iter().find(|s| s.name == *n))
                    .or_else(|| model.schemas.first());
                open.push((name.clone(), schema.map(|s| s.name.clone())));
            }
        }
        for (db, schema) in open {
            if let Some(schema) = schema {
                self.expanded.insert(schema_node_id(&db, &schema));
                self.expanded
                    .insert(group_node_id(&db, &schema, Group::Tables));
            }
            self.auto_opened.insert(db);
        }
    }

    /// Load the model of every expanded database that has none (and the database list).
    fn load_expanded(&mut self, cx: &mut Context<Self>) {
        let wanted: Vec<String> = {
            let c = self.conns.read(cx);
            c.cache
                .databases
                .data()
                .map(|d| {
                    d.iter()
                        .filter(|d| self.expanded.contains(&database_id(&d.name)))
                        .map(|d| d.name.clone())
                        .collect()
                })
                .unwrap_or_default()
        };
        let stale_dbs = self.conns.read(cx).cache.databases.needs_load();
        if wanted.is_empty() && !stale_dbs {
            return;
        }
        self.conns.update(cx, |c, cx| {
            if stale_dbs && !matches!(c.cache.databases, saveslot_core::Load::Unloaded) {
                c.load_databases(false, cx);
            }
            for db in &wanted {
                c.load_model(db, false, cx);
            }
        });
    }

    // ---- expansion / selection ---------------------------------------------------------------

    /// Show or hide system objects. System schemas are only read from the server while shown.
    pub fn set_show_system(&mut self, on: bool, cx: &mut Context<Self>) {
        self.show_system = on;
        self.conns
            .update(cx, |c, cx| c.set_include_system_schemas(on, cx));
        self.rebuild(cx);
    }

    pub fn toggle(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.expanded.remove(id) {
            self.expanded.insert(id.to_owned());
        }
        self.rebuild(cx);
    }

    fn set_expanded(&mut self, id: &str, expanded: bool, cx: &mut Context<Self>) {
        if self.expanded.contains(id) != expanded {
            self.toggle(id, cx);
        }
    }

    pub fn row_index(&self, id: &str) -> Option<usize> {
        self.rows.iter().position(|r| r.id == id)
    }

    fn selected_row(&self) -> Option<ExplorerRow> {
        let id = self.selected.as_ref()?;
        self.rows.iter().find(|r| &r.id == id).cloned()
    }

    #[cfg(test)]
    pub fn selected_id_for_test(&self) -> Option<String> {
        self.selected.clone()
    }

    pub fn select(&mut self, id: &str, cx: &mut Context<Self>) {
        self.selected = Some(id.to_owned());
        if let Some(ix) = self.row_index(id) {
            self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    /// Expand and scroll to a database (the toolbar's database switcher).
    pub fn reveal_database(&mut self, db: &str, cx: &mut Context<Self>) {
        let id = database_id(db);
        self.expanded.insert(id.clone());
        self.conns.update(cx, |c, cx| c.load_model(db, false, cx));
        self.rebuild(cx);
        self.select(&id, cx);
        if let Some(ix) = self.row_index(&id) {
            self.scroll.scroll_to_item(ix, ScrollStrategy::Top);
        }
    }

    /// Expand the database, schema and group holding `object` and select it (Go to Object).
    pub fn reveal_object(&mut self, object: &ObjectRef, cx: &mut Context<Self>) {
        let db = &object.database;
        self.expanded.insert(database_id(db));
        self.expanded.insert(schema_node_id(db, &object.schema));
        if let Some(g) = Group::of(object.kind) {
            self.expanded.insert(group_node_id(db, &object.schema, g));
        }
        self.conns.update(cx, |c, cx| c.load_model(db, false, cx));
        self.rebuild(cx);
        self.select(&object_node_id(db, &object.id), cx);
    }

    #[cfg(test)]
    pub fn click_for_test(&mut self, id: &str, clicks: usize, cx: &mut Context<Self>) {
        self.on_row_click(id.to_owned(), clicks, cx);
    }

    fn on_row_click(&mut self, id: String, clicks: usize, cx: &mut Context<Self>) {
        self.select(&id, cx);
        let Some(row) = self.rows.iter().find(|r| r.id == id).cloned() else {
            return;
        };
        match &row.kind {
            NodeKind::Object(_) | NodeKind::Partition | NodeKind::Shared(_) => {
                if clicks >= 2 {
                    self.activate(cx);
                } else if row.expanded.is_some() {
                    self.toggle(&id, cx);
                }
            }
            NodeKind::Error { retry_of } => self.retry(&retry_of.clone(), cx),
            NodeKind::Spinner | NodeKind::Hint => {}
            // Without a server these open a file, so a double click means something.
            NodeKind::Column | NodeKind::Index | NodeKind::Constraint(_) | NodeKind::Trigger
                if clicks >= 2 && !self.conns.read(cx).runs_statements() =>
            {
                self.activate(cx);
            }
            _ => {
                if row.expanded.is_some() {
                    self.toggle(&id, cx);
                }
            }
        }
    }

    /// Enter / double click: open a relation, show another object's source, or toggle a container.
    pub fn activate(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row() else {
            return;
        };
        if let NodeKind::Admin(view) = row.kind {
            if let Some(database) = row.database {
                cx.emit(SidebarEvent::OpenAdmin { database, view });
            }
        } else if row.kind == NodeKind::Jobs {
            if let Some(database) = row.database {
                cx.emit(SidebarEvent::OpenJobs { database });
            }
        } else if let Some(target) = self.relation_of(&row) {
            cx.emit(SidebarEvent::Open {
                target,
                sub: SubView::Data,
            });
        } else if let Some(o) = self.object_ref(&row)
            && !o.kind.is_relation()
        {
            cx.emit(SidebarEvent::ShowSource(o));
        } else if !self.conns.read(cx).runs_statements()
            && matches!(
                row.kind,
                NodeKind::Column | NodeKind::Index | NodeKind::Constraint(_) | NodeKind::Partition
            )
            && let Some(object) = self.owner_of(&row)
        {
            let part = (row.kind == NodeKind::Index).then(|| row.label.clone());
            cx.emit(SidebarEvent::OpenPlace { object, part });
        } else if row.expanded.is_some() {
            self.toggle(&row.id, cx);
        }
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let cur = self.selected.as_deref().and_then(|id| self.row_index(id));
        let next = match cur {
            None => 0,
            Some(i) => (i as isize + delta).clamp(0, self.rows.len() as isize - 1) as usize,
        };
        let id = self.rows[next].id.clone();
        self.select(&id, cx);
    }

    fn retry(&mut self, parent_id: &str, cx: &mut Context<Self>) {
        match self
            .rows
            .iter()
            .find(|r| r.id == parent_id)
            .and_then(|r| r.database.clone())
        {
            Some(db) => {
                self.conns.update(cx, |c, cx| c.load_model(&db, true, cx));
            }
            None => {
                self.conns.update(cx, |c, cx| c.load_databases(true, cx));
            }
        }
    }

    // ---- refresh -----------------------------------------------------------------------------

    /// Re-read a database's model; schemas whose fingerprint is unchanged are kept as they are.
    pub fn refresh_database(&mut self, db: &str, cx: &mut Context<Self>) {
        self.conns.update(cx, |c, cx| {
            c.ddl_executed(db, None, cx);
            c.load_model(db, true, cx);
        });
    }

    /// `F5`: refresh the database of the selected node, or the current one.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let db = self
            .selected_row()
            .and_then(|r| r.database)
            .unwrap_or_else(|| self.conns.read(cx).primary_database());
        self.conns.update(cx, |c, cx| c.load_databases(true, cx));
        self.refresh_database(&db, cx);
    }

    // ---- targets, context menu, clipboard ----------------------------------------------------

    fn object_ref(&self, row: &ExplorerRow) -> Option<ObjectRef> {
        let kind = match &row.kind {
            NodeKind::Object(k) | NodeKind::Shared(k) => *k,
            NodeKind::Trigger => ObjectKind::Trigger,
            NodeKind::Partition => ObjectKind::Table,
            _ => return None,
        };
        Some(ObjectRef {
            database: row.database.clone()?,
            schema: row.schema.clone().unwrap_or_default(),
            name: row.label.clone(),
            kind,
            id: row.object.clone()?,
        })
    }

    /// The object a row is listed under: its id starts with that object's.
    fn owner_of(&self, row: &ExplorerRow) -> Option<ObjectRef> {
        self.rows
            .iter()
            .filter(|r| {
                row.id
                    .strip_prefix(r.id.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
            })
            .find_map(|r| self.object_ref(r))
    }

    fn relation_of(&self, row: &ExplorerRow) -> Option<RelationRef> {
        let o = self.object_ref(row)?;
        Some(RelationRef {
            database: o.database,
            schema: o.schema,
            name: o.name,
            kind: relation_kind_of(o.kind)?,
        })
    }

    /// The tables of the selected schema node, from the object model.
    fn selected_schema_tables(&self, cx: &App) -> Option<(String, String, Vec<RelationRef>)> {
        let row = self.selected_row()?;
        if !matches!(row.kind, NodeKind::Schema { .. }) {
            return None;
        }
        let db = row.database?;
        let c = self.conns.read(cx);
        let model = c.models.get(&db)?.model.as_deref()?;
        let schema = model.schemas.iter().find(|s| s.name == row.label)?;
        let tables = schema
            .objects
            .iter()
            .filter(|o| {
                matches!(
                    o.meta.kind,
                    ObjectKind::Table | ObjectKind::PartitionedTable
                )
            })
            .filter_map(|o| {
                Some(RelationRef {
                    database: db.clone(),
                    schema: schema.name.clone(),
                    name: o.meta.name.clone(),
                    kind: relation_kind_of(o.meta.kind)?,
                })
            })
            .collect();
        Some((db, schema.name.clone(), tables))
    }

    fn selected_target(&self) -> Option<RelationRef> {
        self.selected_row().and_then(|r| self.relation_of(&r))
    }

    /// "Open data", "Open structure" and "Info and sizes" name what only a server has. Enter and a
    /// double click go another way, and open the file of a DDL folder.
    fn open_selected(&mut self, sub: SubView, cx: &mut Context<Self>) {
        if self.refuse_without_server(cx) {
            return;
        }
        if let Some(target) = self.selected_target() {
            cx.emit(SidebarEvent::Open { target, sub });
        }
    }

    fn copy(&mut self, text: Option<String>, cx: &mut Context<Self>) {
        if let Some(t) = text {
            cx.write_to_clipboard(ClipboardItem::new_string(t));
        }
    }

    /// `Ctrl+Q`: the facts about the selected object next to the tree; sizes follow from the
    /// server. A second press closes the panel.
    pub fn quick_documentation(&mut self, cx: &mut Context<Self>) {
        if self.quick.take().is_some() {
            cx.notify();
            return;
        }
        let Some(o) = self.selected_row().and_then(|r| self.object_ref(&r)) else {
            return;
        };
        let doc = {
            let c = self.conns.read(cx);
            c.models
                .get(&o.database)
                .and_then(|m| Some((m.model.as_deref()?, m.index.as_deref()?)))
                .and_then(|(model, index)| saveslot_model::quick_doc(model, index, &o.id))
        };
        let Some(doc) = doc else { return };
        // Row counts and sizes come from a server.
        let sizes = relation_kind_of(o.kind).filter(|_| self.conns.read(cx).runs_statements());
        let task = sizes.map(|_| {
            let weak = self.conns.downgrade();
            cx.spawn(async move |this, cx| {
                let tag = ActionTag::new(t!(
                    "action-read-sizes",
                    target = format!("{}.{}", o.schema, o.name)
                ));
                let res = ProfileConnections::relation_info(
                    &weak,
                    cx,
                    &o.database,
                    &o.schema,
                    &o.name,
                    &tag,
                )
                .await;
                this.update(cx, |t, cx| {
                    if let (Some(q), Ok((stats, estimate))) = (t.quick.as_mut(), res) {
                        if let Some(e) = estimate {
                            q.extra.push(("Rows (estimate)".into(), group_digits(e)));
                        }
                        if let Some(b) = stats.total_bytes {
                            q.extra.push(("Size".into(), format_size(b)));
                        }
                        cx.notify();
                    }
                })
                .ok();
            })
        });
        self.quick = Some(QuickPanel {
            doc,
            extra: Vec::new(),
            _task: task,
        });
        cx.notify();
    }

    #[cfg(test)]
    pub fn quick_for_test(&self) -> Option<(String, Vec<(String, String)>)> {
        let q = self.quick.as_ref()?;
        Some((
            q.doc.title.clone(),
            q.doc.lines.iter().chain(&q.extra).cloned().collect(),
        ))
    }

    fn selected_object(&self) -> Option<ObjectRef> {
        self.selected_row().and_then(|r| self.object_ref(&r))
    }

    /// From a database row (a schema or extension) or a schema row.
    fn new_object(&mut self, kind: DraftKind, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row() else {
            return;
        };
        let schema = match &row.kind {
            NodeKind::Schema { .. } => Some(row.label.clone()),
            // An extension goes into `public` unless chosen from a schema.
            NodeKind::Database => Some("public".to_owned()),
            _ => None,
        };
        if let (Some(database), Some(schema)) = (row.database, schema) {
            cx.emit(SidebarEvent::Dialog(ObjectTarget::New {
                database,
                schema,
                kind,
            }));
        }
    }

    fn selected_schema(&self) -> Option<(String, String)> {
        let row = self.selected_row()?;
        match &row.kind {
            NodeKind::Schema { .. } => Some((row.database.clone()?, row.label.clone())),
            _ => None,
        }
    }

    fn modify_object(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row() else {
            return;
        };
        let target = match &row.kind {
            NodeKind::Schema { .. } => row.database.map(|database| ObjectTarget::Modify {
                database,
                schema: row.label.clone(),
                name: row.label,
                kind: None,
                table: None,
            }),
            NodeKind::Index => self.column_parent(&row, cx).map(|t| ObjectTarget::Modify {
                database: t.database,
                schema: t.schema,
                name: row.label,
                kind: None,
                table: Some(t.name),
            }),
            _ => self.object_ref(&row).map(|o| ObjectTarget::Modify {
                database: o.database,
                schema: o.schema,
                name: o.name,
                kind: Some(o.kind),
                table: None,
            }),
        };
        if let Some(target) = target {
            cx.emit(SidebarEvent::Dialog(target));
        }
    }

    /// From a schema row (a routine) or a table row (a trigger or rule on it).
    fn new_routine(&mut self, kind: ObjectKind, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row() else {
            return;
        };
        let target = match &row.kind {
            NodeKind::Schema { .. } => row.database.map(|d| (d, row.label, None)),
            _ => self
                .relation_of(&row)
                .map(|r| (r.database, r.schema, Some(r.name))),
        };
        if let Some((database, schema, table)) = target {
            cx.emit(SidebarEvent::NewRoutine {
                database,
                schema,
                kind,
                table,
            });
        }
    }

    fn edit_comment(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row() else {
            return;
        };
        let column = (row.kind == NodeKind::Column).then(|| row.label.clone());
        let object = match &column {
            Some(_) => self.column_parent(&row, cx),
            None => self.object_ref(&row),
        };
        let Some(object) = object else { return };
        if self.refuse_without_server(cx) {
            return;
        }
        let (current, can) = {
            let c = self.conns.read(cx);
            let found = c
                .models
                .get(&object.database)
                .and_then(|m| Some((m.model.as_deref()?, m.index.as_deref()?)))
                .and_then(|(model, index)| index.get(model, &object.id));
            let current = match (&column, found) {
                (Some(name), Some(o)) => o.column_comment(name),
                (None, Some(o)) => o.meta.comment.clone(),
                _ => None,
            }
            .unwrap_or_default();
            let info = c.session.info();
            (
                current,
                info.capabilities.contains(Capabilities::COMMENTS) && !info.read_only,
            )
        };
        if can {
            cx.emit(SidebarEvent::EditComment {
                object,
                column,
                current,
            });
        }
    }

    /// The table or view a column row belongs to.
    fn column_parent(&self, row: &ExplorerRow, cx: &App) -> Option<ObjectRef> {
        let (database, id) = (row.database.clone()?, row.object.clone()?);
        let c = self.conns.read(cx);
        let st = c.models.get(&database)?;
        let object = st.index.as_deref()?.get(st.model.as_deref()?, &id)?;
        Some(ObjectRef {
            database,
            schema: row.schema.clone().unwrap_or_default(),
            name: object.meta.name.clone(),
            kind: object.meta.kind,
            id,
        })
    }

    /// See [`ProfileConnections::refuse_without_server`].
    fn refuse_without_server(&self, cx: &mut Context<Self>) -> bool {
        self.conns.update(cx, |c, cx| c.refuse_without_server(cx))
    }

    /// Read the selected schema at `level` (`None`: by object count again).
    fn set_schema_level(&mut self, level: Option<Level>, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row() else {
            return;
        };
        if !matches!(row.kind, NodeKind::Schema { .. }) {
            return;
        }
        if self.refuse_without_server(cx) {
            return;
        }
        if let Some(db) = row.database {
            self.conns
                .update(cx, |c, cx| c.set_schema_level(&db, &row.label, level, cx));
        }
    }

    /// Show every database of the server, or only the current one.
    pub fn set_all_databases(&mut self, on: bool, cx: &mut Context<Self>) {
        self.all_databases = on;
        save_flag(&self.conns, "alldbs", on, cx);
        self.rebuild(cx);
    }

    pub fn toggle_favorite(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected_row().and_then(|r| r.object) else {
            return;
        };
        if !self.favorites.remove(&id) {
            self.favorites.insert(id);
        }
        save_favorites(&self.conns, &self.favorites, cx);
        self.rebuild(cx);
    }
}

fn load_flag(conns: &Entity<ProfileConnections>, name: &str, cx: &App) -> bool {
    cx.global::<AppState>()
        .db
        .kv_get(&format!("{name}:{}", conns.read(cx).profile.id))
        .is_some_and(|v| v == "1")
}

fn save_flag(conns: &Entity<ProfileConnections>, name: &str, on: bool, cx: &App) {
    if let Err(e) = cx.global::<AppState>().db.kv_set(
        &format!("{name}:{}", conns.read(cx).profile.id),
        if on { "1" } else { "0" },
    ) {
        tracing::warn!("{name} could not be saved: {e}");
    }
}

/// The quick documentation panel: the model's facts, then the sizes once the server answered.
struct QuickPanel {
    doc: QuickDoc,
    extra: Vec<(String, String)>,
    _task: Option<gpui_kit::Task<()>>,
}

fn favorites_key(conns: &Entity<ProfileConnections>, cx: &App) -> String {
    format!("favorites:{}", conns.read(cx).profile.id)
}

/// Favorites are kept per profile in `saveslot.db` (a JSON list of object ids).
fn load_favorites(conns: &Entity<ProfileConnections>, cx: &App) -> HashSet<ObjectId> {
    cx.global::<AppState>()
        .db
        .kv_get(&favorites_key(conns, cx))
        .and_then(|j| serde_json::from_str::<Vec<ObjectId>>(&j).ok())
        .map(|v| v.into_iter().collect())
        .unwrap_or_default()
}

fn save_favorites(conns: &Entity<ProfileConnections>, favs: &HashSet<ObjectId>, cx: &App) {
    let mut v: Vec<&ObjectId> = favs.iter().collect();
    v.sort();
    if let Ok(json) = serde_json::to_string(&v)
        && let Err(e) = cx
            .global::<AppState>()
            .db
            .kv_set(&favorites_key(conns, cx), &json)
    {
        tracing::warn!("favorites could not be saved: {e}");
    }
}

impl Focusable for SchemaSidebar {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Horizontal step of one tree level.
const INDENT: f32 = 14.;
/// Left padding of the top level.
const ROW_PAD: f32 = 6.;
/// Width of the chevron column; the indent guides run through its centre.
const CHEVRON_W: f32 = 12.;
const ROW_HEIGHT: f32 = 26.;

/// The colour family of a row's icon. Containers (schemas, groups, sections) stay neutral so the
/// objects stand out, and each object kind keeps one colour everywhere in the tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tone {
    Neutral,
    Primary,
    Blue,
    Magenta,
    Cyan,
    Green,
    Yellow,
    Danger,
}

impl Tone {
    fn color(self, theme: &gpui_kit::component::theme::Theme, shade: Shade) -> gpui_kit::Hsla {
        let base = match self {
            Tone::Neutral => return theme.muted_foreground,
            Tone::Danger => return theme.danger,
            Tone::Primary => theme.primary,
            Tone::Blue => theme.blue,
            Tone::Magenta => theme.magenta,
            Tone::Cyan => theme.cyan,
            Tone::Green => theme.green,
            Tone::Yellow => theme.yellow,
        };
        match shade {
            Shade::Light => icon_tint(base, false),
            Shade::Dark => icon_tint(base, true),
            // Chosen to be seen as they are.
            Shade::HighLight | Shade::HighDark => base,
        }
    }
}

/// The theme's colour with its hue kept, made strong enough to tell apart on a thin 14 px icon.
/// The pastel themes use very light status colours (lightness 0.79 on dark), which read as white
/// on an icon's strokes, so the kinds looked all the same.
fn icon_tint(c: gpui_kit::Hsla, dark: bool) -> gpui_kit::Hsla {
    // A grey (a monochrome theme's primary) has no hue to strengthen: saturating it would turn
    // it red.
    if c.s < 0.05 {
        return c;
    }
    let (min_s, l) = if dark {
        (0.65, c.l.clamp(0.58, 0.68))
    } else {
        (0.55, c.l.clamp(0.36, 0.46))
    };
    gpui_kit::hsla(c.h, c.s.max(min_s), l, c.a)
}

fn group_icon(group: Group) -> IconName {
    match group {
        Group::Tables => IconName::Table,
        Group::Views => IconName::Eye,
        Group::MaterializedViews => IconName::Layers,
        Group::ForeignTables => IconName::Server,
        Group::Sequences => IconName::ListOrdered,
        Group::Functions | Group::Procedures => IconName::SquareFunction,
        Group::Aggregates => IconName::Sigma,
        Group::Types => IconName::Shapes,
        Group::Collations => IconName::CaseSensitive,
        Group::Operators => IconName::Equal,
        Group::Extensions => IconName::Puzzle,
        Group::Events => IconName::Clock,
    }
}

pub(crate) fn object_icon(kind: ObjectKind) -> IconName {
    match kind {
        ObjectKind::Table | ObjectKind::VirtualTable => IconName::Table,
        ObjectKind::PartitionedTable => IconName::Table2,
        ObjectKind::View => IconName::Eye,
        ObjectKind::MaterializedView => IconName::Layers,
        ObjectKind::ForeignTable | ObjectKind::ForeignServer => IconName::Server,
        ObjectKind::Sequence => IconName::ListOrdered,
        ObjectKind::Function | ObjectKind::Procedure => IconName::SquareFunction,
        ObjectKind::Aggregate => IconName::Sigma,
        ObjectKind::Type | ObjectKind::Domain => IconName::Shapes,
        ObjectKind::Collation => IconName::CaseSensitive,
        ObjectKind::Operator => IconName::Equal,
        ObjectKind::Trigger | ObjectKind::EventTrigger => IconName::Workflow,
        ObjectKind::Rule => IconName::ScrollText,
        ObjectKind::Policy => IconName::ShieldCheck,
        ObjectKind::Extension => IconName::Puzzle,
        ObjectKind::ForeignDataWrapper => IconName::Plug,
        ObjectKind::Publication => IconName::Rss,
        ObjectKind::Subscription => IconName::Radio,
        ObjectKind::Region => IconName::Globe,
        ObjectKind::Job | ObjectKind::Event => IconName::Clock,
        ObjectKind::User => IconName::User,
        ObjectKind::Role => IconName::ShieldCheck,
        ObjectKind::Changefeed => IconName::Activity,
    }
}

fn object_tone(kind: ObjectKind) -> Tone {
    match kind {
        ObjectKind::Table | ObjectKind::PartitionedTable | ObjectKind::VirtualTable => Tone::Blue,
        ObjectKind::View => Tone::Magenta,
        ObjectKind::MaterializedView | ObjectKind::ForeignTable => Tone::Cyan,
        ObjectKind::Sequence => Tone::Yellow,
        ObjectKind::Function | ObjectKind::Procedure | ObjectKind::Aggregate => Tone::Green,
        _ => Tone::Neutral,
    }
}

/// The icon of a row and its colour.
fn row_icon(kind: &NodeKind, expanded: Option<bool>, badges: &[Badge]) -> (IconName, Tone) {
    match kind {
        NodeKind::SystemFolder => (IconName::Folder, Tone::Neutral),
        NodeKind::Group(g) => (group_icon(*g), Tone::Neutral),
        NodeKind::Section(s) => (
            match s {
                Section::Columns => IconName::Columns3,
                Section::Indexes => IconName::Zap,
                Section::Constraints => IconName::KeyRound,
                Section::Triggers => IconName::Workflow,
                Section::Partitions => IconName::Table2,
            },
            Tone::Neutral,
        ),
        NodeKind::SharedGroup => (IconName::Server, Tone::Neutral),
        NodeKind::Favorites => (IconName::Star, Tone::Yellow),
        NodeKind::Database => (IconName::Database, Tone::Primary),
        NodeKind::Schema { .. } => (
            if expanded == Some(true) {
                IconName::FolderOpen
            } else {
                IconName::Folder
            },
            Tone::Neutral,
        ),
        NodeKind::Object(k) | NodeKind::Shared(k) => (object_icon(*k), object_tone(*k)),
        NodeKind::Partition => (IconName::Table2, Tone::Blue),
        NodeKind::Column if badges.contains(&Badge::PrimaryKey) => {
            (IconName::KeyRound, Tone::Yellow)
        }
        NodeKind::Column if badges.contains(&Badge::ForeignKey) => (IconName::Link, Tone::Blue),
        NodeKind::Column => (IconName::RectangleVertical, Tone::Neutral),
        NodeKind::Index => (IconName::Zap, Tone::Neutral),
        NodeKind::Constraint(k) => match k {
            ConstraintKind::PrimaryKey => (IconName::KeyRound, Tone::Yellow),
            ConstraintKind::ForeignKey => (IconName::Link, Tone::Blue),
            ConstraintKind::Unique => (IconName::FingerprintPattern, Tone::Neutral),
            ConstraintKind::Check => (IconName::CircleCheck, Tone::Green),
            ConstraintKind::Exclusion => (IconName::CircleSlash, Tone::Neutral),
        },
        NodeKind::Trigger => (IconName::Workflow, Tone::Neutral),
        NodeKind::Spinner => (IconName::Loader, Tone::Neutral),
        NodeKind::Error { .. } => (IconName::TriangleAlert, Tone::Danger),
        NodeKind::Hint => (IconName::Info, Tone::Neutral),
        NodeKind::Jobs | NodeKind::Admin(_) => (IconName::Activity, Tone::Neutral),
    }
}

/// The badges shown as tags. Row-level security is an icon instead (it is on for most tables of
/// some schemas, and the same words on every row drowned the names), and a column's key icon
/// already says PK or FK.
fn badge_tags<'a>(kind: &NodeKind, badges: &'a [Badge]) -> impl Iterator<Item = &'static str> + 'a {
    let column = *kind == NodeKind::Column;
    badges
        .iter()
        .filter(move |b| match b {
            Badge::RowSecurity => false,
            Badge::PrimaryKey | Badge::ForeignKey => !column,
            _ => true,
        })
        .map(|b| b.label())
}

/// A row's detail split into a count, shown as a pill at the end of the row, and a note, shown
/// muted after the label. The model puts a container's count first ("385", or "466 · sources"
/// once a schema has a read level); anything else (a column's type, a routine's arguments, the
/// progress of a refresh) is a note.
fn split_detail(detail: &str) -> (Option<u64>, Option<&str>) {
    let (head, rest) = match detail.split_once(" · ") {
        Some((head, rest)) => (head, Some(rest)),
        None => (detail, None),
    };
    match head.parse::<u64>() {
        Ok(n) if head.bytes().all(|b| b.is_ascii_digit()) => (Some(n), rest),
        _ => (None, Some(detail)),
    }
}

/// The filter matches of `label` that can be highlighted: in bounds, on character boundaries,
/// sorted and not overlapping (what `StyledText` needs).
fn match_ranges(label: &str, ranges: &[std::ops::Range<usize>]) -> Vec<std::ops::Range<usize>> {
    let mut valid: Vec<_> = ranges
        .iter()
        .filter(|r| {
            r.start < r.end
                && r.end <= label.len()
                && label.is_char_boundary(r.start)
                && label.is_char_boundary(r.end)
        })
        .cloned()
        .collect();
    valid.sort_by_key(|r| r.start);
    let mut out: Vec<std::ops::Range<usize>> = Vec::with_capacity(valid.len());
    for r in valid {
        if out.last().is_none_or(|last| r.start >= last.end) {
            out.push(r);
        }
    }
    out
}

/// A table being dragged in the tree (onto a schema: copy it there).
#[derive(Clone)]
pub struct DraggedRelation(pub RelationRef);

/// What follows the pointer while a table is dragged.
struct DragLabel(gpui_kit::SharedString);

impl gpui_kit::Render for DragLabel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(cx.theme().popover)
            .border_1()
            .border_color(cx.theme().border)
            .text_size(px(12.))
            .child(self.0.clone())
    }
}

/// Tables (not views): what can be copied with its rows and keys.
fn is_copyable(t: &RelationRef) -> bool {
    matches!(
        t.kind,
        saveslot_core::RelationKind::Table | saveslot_core::RelationKind::PartitionedTable
    )
}

fn copy_event(t: RelationRef, target: Option<(String, String)>) -> SidebarEvent {
    SidebarEvent::Copy {
        database: t.database.clone(),
        source: crate::copy_dialog::CopySource::Tables {
            schema: t.schema.clone(),
            tables: vec![t],
        },
        target,
    }
}

/// Which context menu a row has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MenuKind {
    Database,
    Schema,
    Relation,
    Object,
    /// A function, procedure, trigger or rule: editable.
    Code,
    Index,
    Column,
    Other,
}

#[cfg(test)]
impl MenuKind {
    pub(crate) const ALL: [Self; 8] = [
        Self::Database,
        Self::Schema,
        Self::Relation,
        Self::Object,
        Self::Code,
        Self::Index,
        Self::Column,
        Self::Other,
    ];
}

/// The context menu of a row of a DDL folder: the labels and the actions, which all work without a
/// server.
pub(crate) fn ddl_menu_items(kind: MenuKind) -> &'static [(&'static str, &'static str)] {
    match kind {
        MenuKind::Database | MenuKind::Other => &[("Refresh", "Refresh")],
        MenuKind::Schema => &[
            ("Show diagram", "ShowDiagram"),
            ("Compare schema…", "CompareSchema"),
            ("Save model snapshot", "SaveSnapshot"),
            ("Generate SQL…", "GenerateSql"),
            ("Refresh", "Refresh"),
        ],
        MenuKind::Relation => &[
            ("Find usages / rename…", "FindUsages"),
            ("Show diagram", "ShowDiagram"),
            ("View source", "ShowSource"),
            ("Generate SQL…", "GenerateSql"),
            ("Copy DDL", "CopyDdl"),
            ("Dependencies", "ShowDependencies"),
            ("Virtual keys and columns…", "EditVirtualKeys"),
            ("Quick documentation", "ShowDocumentation"),
            ("Copy name", "CopyName"),
            ("Copy qualified name", "CopyQualifiedName"),
            ("Add to or remove from favorites", "ToggleFavorite"),
            ("Add to or remove from bookmarks", "ToggleBookmark"),
            ("Refresh", "Refresh"),
        ],
        MenuKind::Object | MenuKind::Code => &[
            ("View source", "ShowSource"),
            ("Generate SQL…", "GenerateSql"),
            ("Copy DDL", "CopyDdl"),
            ("Dependencies", "ShowDependencies"),
            ("Quick documentation", "ShowDocumentation"),
            ("Copy name", "CopyName"),
            ("Add to or remove from favorites", "ToggleFavorite"),
            ("Add to or remove from bookmarks", "ToggleBookmark"),
            ("Refresh", "Refresh"),
        ],
        MenuKind::Index => &[("Copy name", "CopyName"), ("Refresh", "Refresh")],
        MenuKind::Column => &[("Find usages / rename…", "FindUsages")],
    }
}

/// Whether an object of this kind has a source editor (*Edit…*).
pub(crate) fn has_editor(kind: ObjectKind, caps: Capabilities) -> bool {
    matches!(kind, ObjectKind::Function | ObjectKind::Procedure)
        && caps.contains(Capabilities::ROUTINES)
        || kind == ObjectKind::Trigger && caps.contains(Capabilities::TRIGGERS)
        || kind == ObjectKind::Rule && caps.contains(Capabilities::RULES)
}

/// Whether an object dialog can change an object of this kind here.
fn can_modify(kind: ObjectKind, caps: Capabilities) -> bool {
    match kind {
        ObjectKind::View => true,
        ObjectKind::MaterializedView => caps.contains(Capabilities::MATERIALIZED_VIEWS),
        ObjectKind::Sequence | ObjectKind::Type => caps.contains(Capabilities::USER_TYPES),
        ObjectKind::Domain | ObjectKind::Extension => {
            caps.contains(Capabilities::DOMAINS_AND_EXTENSIONS)
        }
        _ => false,
    }
}

fn database_menu(mut menu: PopupMenu, caps: Capabilities, maintenance: bool) -> PopupMenu {
    if maintenance && caps.contains(Capabilities::MAINTENANCE) {
        menu = menu.menu("Maintenance…", Box::new(RunMaintenance));
    }
    if caps.contains(Capabilities::USER_TYPES) {
        menu = menu.menu("New schema…", Box::new(NewSchema));
    }
    if caps.contains(Capabilities::DOMAINS_AND_EXTENSIONS) {
        menu = menu.menu("New extension…", Box::new(NewExtension));
    }
    if manages_roles(caps) {
        menu = menu.menu("Roles…", Box::new(ManageRoles));
    }
    menu
}

/// Whether a data source offers an administration view.
pub(crate) fn admin_offered(caps: Capabilities, view: saveslot_model::AdminView) -> bool {
    use saveslot_model::AdminView;
    match view {
        AdminView::Activity => caps.contains(Capabilities::ACTIVITY),
        AdminView::Locks => caps.contains(Capabilities::LOCKS),
        AdminView::Settings => caps.contains(Capabilities::SERVER_SETTINGS),
        AdminView::Statements => caps.contains(Capabilities::STATEMENT_STATS),
        AdminView::Roles => manages_roles(caps),
    }
}

/// PostgreSQL's roles, or MySQL's accounts and roles.
fn manages_roles(caps: Capabilities) -> bool {
    caps.contains(Capabilities::ROLES) || caps.contains(Capabilities::ACCOUNTS_WITH_HOSTS)
}

fn render_row(
    row: &ExplorerRow,
    selected: bool,
    view: &Entity<SchemaSidebar>,
    cx: &App,
) -> gpui_kit::AnyElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let id = row.id.clone();
    let indent = ROW_PAD + row.depth as f32 * INDENT;
    // The selection is tinted with the accent colour and marked with a bar at its left edge: a
    // theme's list colours can make it look the same as a hovered row.
    let (hover_bg, active_bg) = (theme.list_hover, crate::theme::tint(theme.primary, 0.2, cx));
    let shade = Shade::of(cx);
    let mut el = h_flex()
        .id(gpui_kit::SharedString::from(row.id.clone()))
        .debug_selector(|| format!("row-{}", row.id))
        .relative()
        .h(px(ROW_HEIGHT))
        .w_full()
        .gap(px(6.))
        .pl(px(indent))
        .pr(px(6.))
        .rounded(ui::RADIUS)
        .cursor_pointer()
        .map(|el| {
            if selected {
                el.bg(active_bg).child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(5.))
                        .bottom(px(5.))
                        .w(px(2.))
                        .rounded_full()
                        .bg(theme.primary),
                )
            } else {
                el.hover(move |s| s.bg(hover_bg))
            }
        });
    // Indent guides: one hairline per ancestor level, through the centre of its chevron, so the
    // eye can follow a long list back to its group and schema.
    let guide = crate::theme::edge(theme.border, 0.7, cx);
    for level in 0..row.depth {
        el = el.child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(ROW_PAD + level as f32 * INDENT + CHEVRON_W / 2.))
                .w(px(1.))
                .bg(guide),
        );
    }
    // The chevron column is kept for leaves too, so labels line up.
    el = el.child(
        div()
            .flex_shrink_0()
            .w(px(CHEVRON_W))
            .flex()
            .justify_center()
            .children(row.expanded.map(|open| {
                Icon::new(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size_3()
                .text_color(muted)
            })),
    );
    let (icon, tone) = row_icon(&row.kind, row.expanded, &row.badges);
    el = el.child(if matches!(row.kind, NodeKind::Spinner) {
        Spinner::new().xsmall().into_any_element()
    } else if matches!(row.kind, NodeKind::Database) {
        // A database shows the engine it lives in.
        let engine = view.read(cx).conns.read(cx).session.info().engine;
        EngineIcon::new(engine, px(14.)).into_any_element()
    } else {
        Icon::new(icon)
            .size(px(14.))
            .flex_shrink_0()
            .text_color(tone.color(theme, shade))
            .into_any_element()
    });

    // The label, then its note in the muted colour, as one text so a long name and its type are
    // cut off together with an ellipsis. Filter matches are highlighted.
    let (count, note) = row
        .detail
        .as_deref()
        .map(split_detail)
        .unwrap_or((None, None));
    let mut text = row.label.clone();
    let mut highlights: Vec<(std::ops::Range<usize>, gpui_kit::HighlightStyle)> =
        match_ranges(&row.label, &row.highlight)
            .into_iter()
            .map(|r| {
                (
                    r,
                    gpui_kit::HighlightStyle {
                        background_color: Some(crate::theme::tint(theme.warning, 0.35, cx)),
                        ..Default::default()
                    },
                )
            })
            .collect();
    if let Some(note) = note {
        text.push_str("  ");
        let start = text.len();
        text.push_str(note);
        highlights.push((
            start..text.len(),
            gpui_kit::HighlightStyle {
                color: Some(muted),
                ..Default::default()
            },
        ));
    }
    let label_color = match &row.kind {
        NodeKind::Error { .. } => theme.danger,
        NodeKind::Hint | NodeKind::Spinner | NodeKind::Schema { system: true } => muted,
        _ => theme.foreground,
    };
    let weight = match &row.kind {
        NodeKind::Database => gpui_kit::FontWeight::SEMIBOLD,
        NodeKind::Schema { .. } => gpui_kit::FontWeight::MEDIUM,
        _ => gpui_kit::FontWeight::NORMAL,
    };
    el = el.child(
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_size(ui::text::MD)
            .font_weight(weight)
            .text_color(label_color)
            .child(gpui_kit::StyledText::new(text).with_highlights(highlights)),
    );

    // Trailing markers: tags, row-level security, lock, favorite, then the count.
    for tag in badge_tags(&row.kind, &row.badges) {
        // The badge's pixel corners match the sidebar, plus the selection tint on the selected row.
        let surface = if selected {
            theme.sidebar.blend(active_bg)
        } else {
            theme.sidebar
        };
        el = el.child(ui::badge_on(tag, muted, surface, cx));
    }
    if row.badges.contains(&Badge::RowSecurity) {
        el = el.child(
            div()
                .id(gpui_kit::SharedString::from(format!("{}#rls", row.id)))
                .flex_shrink_0()
                .child(Icon::new(IconName::ShieldCheck).size_3().text_color(muted))
                .tooltip(|window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(t!("sidebar-rls-tip"))
                        .build(window, cx)
                }),
        );
    }
    if row.lock {
        el = el.child(
            div()
                .id(gpui_kit::SharedString::from(format!("{}#lock", row.id)))
                .flex_shrink_0()
                .child(Icon::new(IconName::Lock).size_3().text_color(muted))
                .tooltip(|window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(t!("sidebar-lock-tip"))
                        .build(window, cx)
                }),
        );
    }
    if row.favorite {
        el = el.child(Icon::new(IconName::Star).size_3().text_color(theme.yellow));
    }
    if let Some(n) = count {
        el = el.child(
            div()
                .flex_shrink_0()
                .min_w(px(20.))
                .px(px(5.))
                .rounded_full()
                .bg(if selected {
                    theme.background.opacity(0.6)
                } else {
                    theme.muted
                })
                .text_center()
                .text_size(ui::text::XS)
                .text_color(muted)
                .child(group_digits(i64::try_from(n).unwrap_or(i64::MAX))),
        );
    }
    if matches!(row.kind, NodeKind::Error { .. }) {
        el = el.child(
            Label::new(t!("sidebar-retry"))
                .text_color(theme.link)
                .text_size(ui::text::SM),
        );
    }
    let caps = view.read(cx).conns.read(cx).session.info().capabilities;
    let maintains = crate::maintenance_dialog::maintenance_menus(
        view.read(cx).conns.read(cx).session.info().engine,
    );
    // Dump and restore: the server's client tools, or a SQLite file's backup (Phase 13g).
    let client_tools = caps.contains(Capabilities::PG_CLIENT_TOOLS)
        || caps.contains(Capabilities::MYSQL_CLIENT_TOOLS);
    let dumpable = client_tools || caps.contains(Capabilities::FILE_BACKUP);
    let menu_kind = match &row.kind {
        NodeKind::Database => MenuKind::Database,
        NodeKind::Schema { .. } => MenuKind::Schema,
        NodeKind::Object(k) | NodeKind::Shared(k) if k.is_relation() => MenuKind::Relation,
        NodeKind::Partition => MenuKind::Relation,
        NodeKind::Trigger if caps.contains(Capabilities::TRIGGERS) => MenuKind::Code,
        NodeKind::Object(k) | NodeKind::Shared(k) if has_editor(*k, caps) => MenuKind::Code,
        NodeKind::Object(_) | NodeKind::Shared(_) | NodeKind::Trigger => MenuKind::Object,
        NodeKind::Column => MenuKind::Column,
        NodeKind::Index => MenuKind::Index,
        _ => MenuKind::Other,
    };
    let modifiable = match &row.kind {
        NodeKind::Object(k) | NodeKind::Shared(k) => can_modify(*k, caps),
        _ => false,
    };
    // Views and foreign tables are relations too, but the table dialog is for tables.
    let is_table = view
        .read(cx)
        .relation_of(row)
        .is_some_and(|rel| is_copyable(&rel));
    let materialized = row.kind == NodeKind::Object(ObjectKind::MaterializedView);
    let runs = view.read(cx).conns.read(cx).runs_statements();
    if runs
        && matches!(menu_kind, MenuKind::Relation)
        && let Some(rel) = view.read(cx).relation_of(row)
        && is_copyable(&rel)
    {
        el = el.on_drag(DraggedRelation(rel), |d, _, _, cx| {
            let label = format!("Copy {}.{}", d.0.schema, d.0.name);
            cx.new(|_| DragLabel(label.into()))
        });
    }
    if runs
        && matches!(row.kind, NodeKind::Schema { .. })
        && let Some(db) = row.database.clone()
    {
        let (schema, v3, hover) = (row.label.clone(), view.clone(), theme.drop_target);
        el = el
            .drag_over::<DraggedRelation>(move |s, _, _, _| s.bg(hover))
            .on_drop(move |d: &DraggedRelation, _, cx| {
                let target = Some((db.clone(), schema.clone()));
                v3.update(cx, |_, cx| cx.emit(copy_event(d.0.clone(), target)));
            });
    }
    let v1 = view.clone();
    let v2 = view.clone();
    let id2 = id.clone();
    el.on_click(move |ev: &ClickEvent, _, cx| {
        let clicks = ev.click_count();
        let id = id.clone();
        v1.update(cx, |this, cx| this.on_row_click(id, clicks, cx));
    })
    .on_mouse_down(MouseButton::Right, move |_, window, cx| {
        let id = id2.clone();
        v2.update(cx, |this, cx| {
            this.select(&id, cx);
            window.focus(&this.focus, cx);
        });
    })
    .context_menu(move |menu, _, cx| match menu_kind {
        _ if !runs => ddl_menu_items(menu_kind)
            .iter()
            // A diagram starts from a table, not from a view.
            .filter(|(_, action)| {
                menu_kind != MenuKind::Relation || is_table || *action != "ShowDiagram"
            })
            .fold(menu, |menu, (label, action)| {
                match cx.build_action(&format!("saveslot::{action}"), None) {
                    Ok(action) => menu.menu(*label, action),
                    Err(_) => menu,
                }
            }),
        MenuKind::Database if dumpable => database_menu(menu, caps, maintains.database)
            .menu("Search data…", Box::new(SearchData))
            .menu("Run SQL script…", Box::new(RunSqlScript))
            .menu("Back up (dump)…", Box::new(DumpDatabase))
            .menu("Restore…", Box::new(RestoreDatabase))
            .menu("Refresh", Box::new(Refresh)),
        MenuKind::Database => database_menu(menu, caps, maintains.database)
            .menu("Search data…", Box::new(SearchData))
            .menu("Run SQL script…", Box::new(RunSqlScript))
            .menu("Refresh", Box::new(Refresh)),
        MenuKind::Schema => {
            let m = menu
                .menu("Search data…", Box::new(SearchData))
                .menu("Read names only", Box::new(ReadSchemaNames))
                .menu("Read structure", Box::new(ReadSchemaStructure))
                .menu("Read structure and sources", Box::new(ReadSchemaSources))
                .menu(
                    "Choose the level by object count",
                    Box::new(ResetSchemaLevel),
                )
                .menu("Export tables…", Box::new(ExportSchemaTables))
                .menu("Grants…", Box::new(EditGrants));
            let m = if maintains.schema {
                m.menu("Maintenance…", Box::new(RunMaintenance))
            } else {
                m
            };
            let m = m
                .menu("New table…", Box::new(NewTable))
                .menu("Import into new table…", Box::new(ImportIntoNewTable))
                .menu("Copy tables to…", Box::new(CopySchemaTablesTo));
            let m = if caps.contains(Capabilities::ROUTINES) {
                m.menu("New function…", Box::new(NewFunction))
                    .menu("New procedure…", Box::new(NewProcedure))
            } else {
                m
            };
            let mut m = m
                .menu("Show diagram", Box::new(ShowDiagram))
                .menu("Compare schema…", Box::new(CompareSchema))
                .menu("Save model snapshot", Box::new(SaveSnapshot))
                .menu("Generate SQL…", Box::new(GenerateSql))
                .menu("New view…", Box::new(NewView));
            if caps.contains(Capabilities::MATERIALIZED_VIEWS) {
                m = m.menu("New materialized view…", Box::new(NewMaterializedView));
            }
            if caps.contains(Capabilities::USER_TYPES) {
                m = m
                    .menu("New sequence…", Box::new(NewSequence))
                    .menu("New enum type…", Box::new(NewEnum))
                    .menu("New composite type…", Box::new(NewComposite))
                    .menu("Modify schema…", Box::new(ModifyObject));
            }
            if caps.contains(Capabilities::DOMAINS_AND_EXTENSIONS) {
                m = m.menu("New domain…", Box::new(NewDomain));
            }
            let m = if client_tools {
                m.menu("Dump schema…", Box::new(DumpSchema))
            } else {
                m
            };
            m.menu("Refresh", Box::new(Refresh))
        }
        MenuKind::Relation => {
            let m = menu
                .menu("Open data", Box::new(OpenData))
                .menu("Open structure", Box::new(OpenStructure))
                .menu("Find usages / rename…", Box::new(FindUsages));
            let m = if is_table {
                let m = m
                    .menu("Modify table…", Box::new(ModifyTable))
                    .menu("Show diagram", Box::new(ShowDiagram));
                let m = if caps.contains(Capabilities::TRIGGERS) {
                    m.menu("New trigger…", Box::new(NewTrigger))
                } else {
                    m
                };
                if caps.contains(Capabilities::RULES) {
                    m.menu("New rule…", Box::new(NewRule))
                } else {
                    m
                }
            } else {
                m
            };
            let m = if is_table || caps.contains(Capabilities::MATERIALIZED_VIEWS) && materialized {
                m.menu("New index…", Box::new(NewIndex))
            } else {
                m
            };
            let m = if modifiable {
                m.menu("Modify…", Box::new(ModifyObject))
            } else {
                m
            };
            m.menu("Info and sizes", Box::new(OpenInfo))
                .menu("View source", Box::new(ShowSource))
                .menu("Generate SQL…", Box::new(GenerateSql))
                .menu("Copy DDL", Box::new(CopyDdl))
                .menu("Dependencies", Box::new(ShowDependencies))
                .menu("Virtual keys and columns…", Box::new(EditVirtualKeys))
                .menu("Quick documentation", Box::new(ShowDocumentation))
                .menu("Edit comment…", Box::new(EditComment))
                .menu("Copy name", Box::new(CopyName))
                .menu("Copy qualified name", Box::new(CopyQualifiedName))
                .menu("SELECT * in new query tab", Box::new(NewSelectQuery))
                .menu("Add to or remove from favorites", Box::new(ToggleFavorite))
                .menu("Add to or remove from bookmarks", Box::new(ToggleBookmark))
                .menu("Export…", Box::new(ExportRelation))
                .menu("Import data…", Box::new(ImportIntoTable))
                .menu("Generate test data…", Box::new(GenerateTestData))
                .menu("Maintenance…", Box::new(RunMaintenance))
                .menu("Grants…", Box::new(EditGrants))
                .menu(
                    "Backup, restore, export, import…",
                    Box::new(RunCockroachJob),
                )
                .menu("Copy to…", Box::new(CopyRelationTo))
                .menu("Drop…", Box::new(DropObject))
                .menu("Refresh", Box::new(Refresh))
        }
        MenuKind::Index => {
            let m = menu.menu("Modify index…", Box::new(ModifyObject));
            let m = if maintains.index {
                m.menu("Maintenance…", Box::new(RunMaintenance))
            } else {
                m
            };
            m.menu("Copy name", Box::new(CopyName))
                .menu("Refresh", Box::new(Refresh))
        }
        MenuKind::Object => if modifiable {
            menu.menu("Modify…", Box::new(ModifyObject))
        } else {
            menu
        }
        .menu("View source", Box::new(ShowSource))
        .menu("Generate SQL…", Box::new(GenerateSql))
        .menu("Copy DDL", Box::new(CopyDdl))
        .menu("Dependencies", Box::new(ShowDependencies))
        .menu("Quick documentation", Box::new(ShowDocumentation))
        .menu("Edit comment…", Box::new(EditComment))
        .menu("Copy name", Box::new(CopyName))
        .menu("Add to or remove from favorites", Box::new(ToggleFavorite))
        .menu("Add to or remove from bookmarks", Box::new(ToggleBookmark))
        .menu("Drop…", Box::new(DropObject))
        .menu("Refresh", Box::new(Refresh)),
        MenuKind::Code => menu
            .menu("Edit…", Box::new(EditSource))
            .menu("View source", Box::new(ShowSource))
            .menu("Generate SQL…", Box::new(GenerateSql))
            .menu("Copy DDL", Box::new(CopyDdl))
            .menu("Dependencies", Box::new(ShowDependencies))
            .menu("Quick documentation", Box::new(ShowDocumentation))
            .menu("Edit comment…", Box::new(EditComment))
            .menu("Copy name", Box::new(CopyName))
            .menu("Add to or remove from favorites", Box::new(ToggleFavorite))
            .menu("Add to or remove from bookmarks", Box::new(ToggleBookmark))
            .menu("Drop…", Box::new(DropObject))
            .menu("Refresh", Box::new(Refresh)),
        MenuKind::Column => menu
            .menu("Edit comment…", Box::new(EditComment))
            .menu("Find usages / rename…", Box::new(FindUsages)),
        MenuKind::Other => menu.menu("Refresh", Box::new(Refresh)),
    })
    .into_any_element()
}

impl Render for SchemaSidebar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let rows = self.rows.clone();
        let selected = self.selected.clone();
        let theme = cx.theme();
        let (border, muted, theme_sidebar) = (theme.border, theme.muted_foreground, theme.sidebar);
        let list = uniform_list("schema-tree", rows.len(), move |range, _, cx| {
            range
                .map(|ix| {
                    let row = &rows[ix];
                    let sel = selected.as_deref() == Some(row.id.as_str());
                    render_row(row, sel, &view, cx)
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(&self.scroll)
        .size_full()
        .px(ui::space::XS)
        .py(ui::space::XS);
        let filter = self.filter_text(cx);
        let body = if self.no_matches(&filter) {
            no_matches(&filter, cx).into_any_element()
        } else {
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(list)
                .child(Scrollbar::vertical(&self.scroll))
                .into_any_element()
        };

        v_flex()
            .id("schema-sidebar")
            .key_context(CTX_SIDEBAR)
            .track_focus(&self.focus)
            .size_full()
            .bg(theme_sidebar)
            .on_action(cx.listener(|this, _: &SidebarUp, _, cx| this.move_selection(-1, cx)))
            .on_action(cx.listener(|this, _: &SidebarDown, _, cx| this.move_selection(1, cx)))
            .on_action(cx.listener(|this, _: &SidebarLeft, _, cx| {
                if let Some(row) = this.selected_row() {
                    if row.expanded == Some(true) {
                        this.set_expanded(&row.id, false, cx);
                    } else if let Some(parent) = parent_of(&this.rows, &row.id) {
                        this.select(&parent, cx);
                    }
                }
            }))
            .on_action(cx.listener(|this, _: &SidebarRight, _, cx| {
                if let Some(row) = this.selected_row()
                    && row.expanded == Some(false)
                {
                    this.set_expanded(&row.id, true, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SidebarActivate, _, cx| this.activate(cx)))
            .on_action(cx.listener(|this, _: &Refresh, _, cx| this.refresh(cx)))
            .on_action(
                cx.listener(|this, _: &OpenData, _, cx| this.open_selected(SubView::Data, cx)),
            )
            .on_action(cx.listener(|this, _: &OpenStructure, _, cx| {
                this.open_selected(SubView::Structure, cx)
            }))
            .on_action(cx.listener(|this, _: &CopyName, _, cx| {
                let t = this.selected_row().map(|r| r.label);
                this.copy(t, cx)
            }))
            .on_action(cx.listener(|this, _: &CopyQualifiedName, _, cx| {
                let d = this.conns.read(cx).session.info().dialect();
                let t = this.selected_target().map(|t| t.qualified(d));
                this.copy(t, cx)
            }))
            .on_action(cx.listener(|this, _: &ExportRelation, _, cx| {
                if let Some(t) = this.selected_target() {
                    cx.emit(SidebarEvent::Export(t));
                }
            }))
            .on_action(cx.listener(|this, _: &ExportSchemaTables, _, cx| {
                if let Some((database, schema, tables)) = this.selected_schema_tables(cx) {
                    cx.emit(SidebarEvent::ExportTables {
                        database,
                        schema,
                        tables,
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &RunCockroachJob, _, cx| {
                if let Some(t) = this.selected_target() {
                    cx.emit(SidebarEvent::ClusterJob(t));
                }
            }))
            .on_action(cx.listener(|this, _: &FindUsages, _, cx| {
                let Some(row) = this.selected_row() else { return };
                let (target, schema, database, label) = if row.kind == NodeKind::Column {
                    let Some(t) = this.column_parent(&row, cx) else { return };
                    let label = format!("{}.{}.{}", t.schema, t.name, row.label);
                    (
                        saveslot_lang::UsageTarget::Column { owner: t.id, name: row.label.clone() },
                        t.schema,
                        t.database,
                        label,
                    )
                } else if let Some(o) = this.selected_object() {
                    (
                        saveslot_lang::UsageTarget::Object { id: o.id, name: o.name.clone() },
                        o.schema.clone(),
                        o.database,
                        format!("{}.{}", o.schema, o.name),
                    )
                } else {
                    return;
                };
                cx.emit(SidebarEvent::FindUsages { database, schema, target, label });
            }))
            .on_action(cx.listener(|this, _: &EditGrants, _, cx| {
                if let Some(t) = this.selected_target() {
                    cx.emit(SidebarEvent::EditGrants { database: t.database, schema: t.schema, name: Some(t.name) });
                } else if let Some((database, schema)) = this.selected_schema() {
                    cx.emit(SidebarEvent::EditGrants { database, schema, name: None });
                }
            }))
            .on_action(cx.listener(|this, _: &RunMaintenance, _, cx| {
                use crate::maintenance_dialog::Origin;
                let origin = if let Some(row) = this.selected_row().filter(|r| r.kind == NodeKind::Index)
                {
                    this.column_parent(&row, cx).map(|t| Origin::Index {
                        database: t.database,
                        schema: t.schema,
                        table: t.name,
                        name: row.label.clone(),
                    })
                } else if let Some(t) = this.selected_target() {
                    Some(Origin::Relation(t))
                } else if let Some((database, schema)) = this.selected_schema() {
                    Some(Origin::Schema { database, schema })
                } else {
                    this.selected_row()
                        .filter(|r| r.kind == NodeKind::Database)
                        .and_then(|r| r.database.or(Some(r.label)))
                        .map(Origin::Database)
                };
                if let Some(o) = origin {
                    cx.emit(SidebarEvent::Maintenance(o));
                }
            }))
            .on_action(cx.listener(|this, _: &GenerateTestData, window, cx| {
                let Some(t) = this.selected_target() else {
                    return;
                };
                if this.refuse_without_server(cx) {
                    return;
                }
                if matches!(
                    t.kind,
                    saveslot_core::RelationKind::Table | saveslot_core::RelationKind::PartitionedTable
                ) {
                    cx.emit(SidebarEvent::GenerateTestData(t));
                } else {
                    crate::notify::notify(
                        window,
                        cx,
                        crate::notify::Notice::new(
                            crate::notify::Severity::Info,
                            "Cannot generate test data",
                            "Test data can only be generated for a table.",
                        ),
                    );
                }
            }))
            .on_action(cx.listener(|this, _: &ImportIntoTable, window, cx| {
                let Some(t) = this.selected_target() else {
                    return;
                };
                if this.refuse_without_server(cx) {
                    return;
                }
                if matches!(
                    t.kind,
                    saveslot_core::RelationKind::Table | saveslot_core::RelationKind::PartitionedTable
                ) {
                    cx.emit(SidebarEvent::Import {
                        database: t.database.clone(),
                        schema: t.schema.clone(),
                        table: Some(t),
                    });
                } else {
                    crate::notify::notify(
                        window,
                        cx,
                        crate::notify::Notice::new(
                            crate::notify::Severity::Info,
                            "Cannot import",
                            "Data can only be imported into a table. Use \"Import into new table…\" on the schema to create one.",
                        ),
                    );
                }
            }))
            .on_action(cx.listener(|this, _: &CopyRelationTo, _, cx| {
                if let Some(t) = this.selected_target()
                    && is_copyable(&t)
                {
                    cx.emit(copy_event(t, None));
                }
            }))
            .on_action(cx.listener(|this, _: &CopySchemaTablesTo, _, cx| {
                if let Some((database, schema, tables)) = this.selected_schema_tables(cx)
                    && !tables.is_empty()
                {
                    cx.emit(SidebarEvent::Copy {
                        database,
                        source: crate::copy_dialog::CopySource::Tables { schema, tables },
                        target: None,
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &SearchData, _, cx| {
                if let Some(row) = this.selected_row()
                    && let Some(database) = row.database
                {
                    let schema = matches!(row.kind, NodeKind::Schema { .. }).then_some(row.label);
                    cx.emit(SidebarEvent::SearchData { database, schema });
                }
            }))
            .on_action(cx.listener(|this, _: &RunSqlScript, _, cx| {
                if let Some(database) = this.selected_row().and_then(|r| r.database) {
                    cx.emit(SidebarEvent::RunScript { database });
                }
            }))
            .on_action(cx.listener(|this, _: &DumpDatabase, _, cx| {
                if let Some(database) = this.selected_row().and_then(|r| r.database) {
                    cx.emit(SidebarEvent::Dump {
                        database,
                        schema: None,
                        restore: false,
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &RestoreDatabase, _, cx| {
                if let Some(database) = this.selected_row().and_then(|r| r.database) {
                    cx.emit(SidebarEvent::Dump {
                        database,
                        schema: None,
                        restore: true,
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &DumpSchema, _, cx| {
                if let Some(row) = this.selected_row()
                    && matches!(row.kind, NodeKind::Schema { .. })
                    && let Some(database) = row.database
                {
                    cx.emit(SidebarEvent::Dump {
                        database,
                        schema: Some(row.label),
                        restore: false,
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &NewTable, _, cx| {
                if let Some(row) = this.selected_row()
                    && matches!(row.kind, NodeKind::Schema { .. })
                    && let Some(database) = row.database
                {
                    cx.emit(SidebarEvent::Table(crate::table_dialog::TableTarget {
                        database,
                        schema: row.label,
                        table: None,
                    }));
                }
            }))
            .on_action(cx.listener(|this, _: &ModifyTable, _, cx| {
                // The relation, kind included, so an open tab of a partitioned table is found.
                if let Some(r) = this.selected_target() {
                    cx.emit(SidebarEvent::ModifyTable(r));
                }
            }))
            .on_action(cx.listener(|this, _: &ImportIntoNewTable, _, cx| {
                if let Some(row) = this.selected_row()
                    && matches!(row.kind, NodeKind::Schema { .. })
                    && let Some(database) = row.database
                {
                    cx.emit(SidebarEvent::Import {
                        database,
                        schema: row.label,
                        table: None,
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &NewSelectQuery, _, cx| {
                if let Some(t) = this.selected_target() {
                    cx.emit(SidebarEvent::SelectStar(t));
                }
            }))
            .on_action(cx.listener(|this, _: &ShowSource, _, cx| {
                if let Some(o) = this.selected_row().and_then(|r| this.object_ref(&r)) {
                    cx.emit(SidebarEvent::ShowSource(o));
                }
            }))
            .on_action(cx.listener(|this, _: &NewSchema, _, cx| {
                this.new_object(DraftKind::Schema, cx)
            }))
            .on_action(cx.listener(|this, _: &NewExtension, _, cx| {
                this.new_object(DraftKind::Extension, cx)
            }))
            .on_action(cx.listener(|this, _: &NewView, _, cx| {
                this.new_object(DraftKind::View, cx)
            }))
            .on_action(cx.listener(|this, _: &NewMaterializedView, _, cx| {
                this.new_object(DraftKind::MaterializedView, cx)
            }))
            .on_action(cx.listener(|this, _: &NewSequence, _, cx| {
                this.new_object(DraftKind::Sequence, cx)
            }))
            .on_action(cx.listener(|this, _: &NewEnum, _, cx| {
                this.new_object(DraftKind::Enum, cx)
            }))
            .on_action(cx.listener(|this, _: &NewComposite, _, cx| {
                this.new_object(DraftKind::Composite, cx)
            }))
            .on_action(cx.listener(|this, _: &NewDomain, _, cx| {
                this.new_object(DraftKind::Domain, cx)
            }))
            .on_action(cx.listener(|this, _: &NewIndex, _, cx| {
                if let Some(t) = this.selected_row().and_then(|r| this.relation_of(&r)) {
                    cx.emit(SidebarEvent::Dialog(ObjectTarget::New {
                        database: t.database,
                        schema: t.schema,
                        kind: DraftKind::Index { table: t.name },
                    }));
                }
            }))
            .on_action(cx.listener(|this, _: &ManageRoles, _, cx| {
                if let Some(database) = this.selected_row().and_then(|r| r.database) {
                    cx.emit(SidebarEvent::Dialog(ObjectTarget::Roles { database }));
                }
            }))
            .on_action(cx.listener(|this, _: &ModifyObject, _, cx| this.modify_object(cx)))
            .on_action(cx.listener(|this, _: &CompareSchema, _, cx| {
                if let Some((database, schema)) = this.selected_schema() {
                    cx.emit(SidebarEvent::CompareSchema { database, schema });
                }
            }))
            .on_action(cx.listener(|this, _: &ShowDiagram, _, cx| {
                let target = match this.selected_schema() {
                    Some((database, schema)) => Some((database, schema, None)),
                    None => this
                        .selected_object()
                        .map(|o| (o.database, o.schema, Some(o.name))),
                };
                if let Some((database, schema, table)) = target {
                    cx.emit(SidebarEvent::ShowDiagram {
                        database,
                        schema,
                        table,
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &SaveSnapshot, _, cx| {
                if let Some((database, schema)) = this.selected_schema() {
                    cx.emit(SidebarEvent::SaveSnapshot { database, schema });
                }
            }))
            .on_action(cx.listener(|this, _: &GenerateSql, _, cx| {
                let Some(row) = this.selected_row() else {
                    return;
                };
                let target = match &row.kind {
                    NodeKind::Schema { .. } => row.database.map(|d| (d, row.label, None)),
                    _ => this
                        .object_ref(&row)
                        .map(|o| (o.database, o.schema, Some((o.kind, o.name)))),
                };
                if let Some((database, schema, only)) = target {
                    cx.emit(SidebarEvent::GenerateSql {
                        database,
                        schema,
                        only,
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &EditSource, _, cx| {
                if let Some(o) = this.selected_object() {
                    cx.emit(SidebarEvent::EditRoutine(o));
                }
            }))
            .on_action(cx.listener(|this, _: &NewFunction, _, cx| {
                this.new_routine(ObjectKind::Function, cx)
            }))
            .on_action(cx.listener(|this, _: &NewProcedure, _, cx| {
                this.new_routine(ObjectKind::Procedure, cx)
            }))
            .on_action(cx.listener(|this, _: &NewTrigger, _, cx| {
                this.new_routine(ObjectKind::Trigger, cx)
            }))
            .on_action(cx.listener(|this, _: &NewRule, _, cx| {
                this.new_routine(ObjectKind::Rule, cx)
            }))
            .on_action(cx.listener(|this, _: &CopyDdl, _, cx| {
                if let Some(o) = this.selected_row().and_then(|r| this.object_ref(&r)) {
                    cx.emit(SidebarEvent::CopyDdl(o));
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleFavorite, _, cx| this.toggle_favorite(cx)))
            .on_action(cx.listener(|this, _: &ToggleBookmark, _, cx| {
                if let Some(o) = this.selected_object() {
                    cx.emit(SidebarEvent::Bookmark(o));
                }
            }))
            .on_action(
                cx.listener(|this, _: &ShowDocumentation, _, cx| this.quick_documentation(cx)),
            )
            .on_action(cx.listener(|this, _: &ShowDependencies, _, cx| {
                if let Some(o) = this.selected_object() {
                    cx.emit(SidebarEvent::ShowDependencies(o));
                }
            }))
            .on_action(cx.listener(|this, _: &EditVirtualKeys, _, cx| {
                if let Some(o) = this.selected_object() {
                    cx.emit(SidebarEvent::VirtualKeys(o));
                }
            }))
            .on_action(cx.listener(|this, _: &EditComment, _, cx| this.edit_comment(cx)))
            .on_action(cx.listener(|this, _: &DropObject, _, cx| {
                if let Some(o) = this.selected_object() {
                    cx.emit(SidebarEvent::Drop(o));
                }
            }))
            .on_action(
                cx.listener(|this, _: &OpenInfo, _, cx| this.open_selected(SubView::Info, cx)),
            )
            .on_action(cx.listener(|this, _: &ReadSchemaNames, _, cx| {
                this.set_schema_level(Some(Level::Names), cx)
            }))
            .on_action(cx.listener(|this, _: &ReadSchemaStructure, _, cx| {
                this.set_schema_level(Some(Level::Structure), cx)
            }))
            .on_action(cx.listener(|this, _: &ReadSchemaSources, _, cx| {
                this.set_schema_level(Some(Level::Sources), cx)
            }))
            .on_action(
                cx.listener(|this, _: &ResetSchemaLevel, _, cx| this.set_schema_level(None, cx)),
            )
            .child(
                ui::toolbar(cx)
                    .gap(px(2.))
                    .bg(theme_sidebar)
                    .border_color(border)
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .mr(ui::space::XS)
                            .child(
                                Input::new(&self.filter)
                                    .small()
                                    .cleanable(true)
                                    .prefix(Icon::new(IconName::Search).size_3().text_color(muted)),
                            )
                            .child(self.watch_filter_width(cx)),
                    )
                    .child(self.view_menu(cx))
                    .child(
                        ui::icon_button(
                            "sidebar-collapse",
                            IconName::ListCollapse,
                            t!("sidebar-collapse-all"),
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.collapse_all(cx))),
                    )
                    .child(
                        ui::icon_button(
                            "sidebar-refresh",
                            IconName::RefreshCw,
                            t!("explorer-refresh"),
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    ),
            )
            .child(body)
            .children(self.quick.as_ref().map(|q| quick_panel(q, cx)))
    }
}

impl SchemaSidebar {
    /// "View options": what the tree lists and in which order. The button is highlighted while
    /// any option differs from the default, so a tree that looks incomplete explains itself.
    fn view_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity().downgrade();
        let multiple = self
            .conns
            .read(cx)
            .session
            .info()
            .capabilities
            .contains(Capabilities::MULTIPLE_DATABASES);
        let (all, system, empty, sort) = (
            self.all_databases,
            self.show_system,
            !self.hide_empty_groups,
            self.sort,
        );
        let changed = all || system || empty || sort != SortBy::Name;
        ui::icon_button(
            "sidebar-view",
            IconName::SlidersHorizontal,
            t!("sidebar-view-options"),
        )
        .selected(changed)
        .dropdown_menu_with_anchor(gpui_kit::Anchor::TopRight, move |menu, _, _| {
            let item = |label: String, checked: bool, f: fn(&mut Self, &mut Context<Self>)| {
                let me = me.clone();
                PopupMenuItem::new(label)
                    .checked(checked)
                    .on_click(move |_, _, cx| {
                        me.update(cx, f).ok();
                    })
            };
            let mut menu = menu.label(t!("sidebar-show"));
            if multiple {
                menu = menu.item(item(t!("sidebar-show-all-databases"), all, |this, cx| {
                    this.set_all_databases(!this.all_databases, cx)
                }));
            }
            menu.item(item(t!("sidebar-show-system"), system, |this, cx| {
                this.set_show_system(!this.show_system, cx)
            }))
            .item(item(t!("sidebar-show-empty-groups"), empty, |this, cx| {
                this.hide_empty_groups = !this.hide_empty_groups;
                this.rebuild(cx);
            }))
            .separator()
            .label(t!("sidebar-sort"))
            .item(item(
                t!("sidebar-sort-name"),
                sort == SortBy::Name,
                |this, cx| this.set_sort(SortBy::Name, cx),
            ))
            .item(item(
                t!("sidebar-sort-kind"),
                sort == SortBy::Kind,
                |this, cx| this.set_sort(SortBy::Kind, cx),
            ))
        })
    }

    fn set_sort(&mut self, sort: SortBy, cx: &mut Context<Self>) {
        self.sort = sort;
        self.rebuild(cx);
    }

    /// Close everything but the databases, so the tree is back to an overview.
    pub fn collapse_all(&mut self, cx: &mut Context<Self>) {
        let databases: HashSet<&str> = self
            .rows
            .iter()
            .filter(|r| r.kind == NodeKind::Database)
            .map(|r| r.id.as_str())
            .collect();
        self.expanded.retain(|id| databases.contains(id.as_str()));
        self.rebuild(cx);
        if let Some(id) = &self.selected
            && self.row_index(id).is_none()
        {
            self.selected = None;
        }
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }

    /// The filter matches nothing that is loaded: rows are being read or a hint explains why
    /// otherwise, so only a settled, hint-free tree counts.
    fn no_matches(&self, filter: &str) -> bool {
        !filter.trim().is_empty()
            && self.rows.iter().all(|r| {
                r.highlight.is_empty() && !matches!(r.kind, NodeKind::Spinner | NodeKind::Hint)
            })
    }

    fn clear_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));
        self.rebuild(cx);
    }

    pub fn focus_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let h = self.filter.read(cx).focus_handle(cx);
        window.focus(&h, cx);
    }
}

/// Shown in place of the tree when the filter matches nothing.
fn no_matches(filter: &str, cx: &mut Context<SchemaSidebar>) -> impl IntoElement + use<> {
    let muted = cx.theme().muted_foreground;
    v_flex()
        .flex_1()
        .items_center()
        .gap(ui::space::SM)
        .px(ui::space::LG)
        .pt(ui::space::XL)
        .child(crate::anim::art(
            "sidebar-no-matches-art",
            crate::anim::Art::Empty,
            2,
        ))
        .child(Label::new(t!("sidebar-no-matches")).text_size(ui::text::MD))
        .child(
            div()
                .text_center()
                .text_size(ui::text::SM)
                .text_color(muted)
                .child(t!(
                    "sidebar-no-matches-body",
                    filter = filter.trim().to_owned()
                )),
        )
        .child(
            Button::new("sidebar-clear-filter")
                .small()
                .ghost()
                .label(t!("sidebar-clear-filter"))
                .on_click(cx.listener(|this, _, window, cx| this.clear_filter(window, cx))),
        )
}

fn quick_panel(q: &QuickPanel, cx: &mut Context<SchemaSidebar>) -> impl IntoElement + use<> {
    let (border, muted) = (cx.theme().border, cx.theme().muted_foreground);
    let mut col = v_flex()
        .id("quick-doc")
        .max_h(px(260.))
        .overflow_y_scroll()
        .gap_1()
        .p_2()
        .border_t_1()
        .border_color(border)
        .child(
            h_flex()
                .child(div().flex_1().child(Label::new(q.doc.title.clone())))
                .child(
                    Button::new("quick-close")
                        .small()
                        .icon(IconName::X)
                        .with_variant(crate::ui::destructive(cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.quick = None;
                            cx.notify();
                        })),
                ),
        )
        .child(Label::new(q.doc.subtitle.clone()).text_color(muted));
    if let Some(c) = &q.doc.comment {
        col = col.child(Label::new(c.clone()));
    }
    for (i, (k, v)) in q.doc.lines.iter().chain(&q.extra).enumerate() {
        col = col.child(
            h_flex()
                .id(("quick-doc-line", i))
                .gap_2()
                .child(
                    div()
                        .w(px(110.))
                        .child(Label::new(k.clone()).text_color(muted)),
                )
                .child(Label::new(v.clone())),
        );
    }
    col
}

/// Id of the nearest preceding row with a smaller depth.
fn parent_of(rows: &[ExplorerRow], id: &str) -> Option<String> {
    let ix = rows.iter().position(|r| r.id == id)?;
    let depth = rows[ix].depth;
    rows[..ix]
        .iter()
        .rev()
        .find(|r| r.depth < depth)
        .map(|r| r.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_leading_count_becomes_the_pill_and_the_rest_a_note() {
        assert_eq!(split_detail("385"), (Some(385), None));
        assert_eq!(split_detail("466 · sources"), (Some(466), Some("sources")));
        assert_eq!(split_detail("integer"), (None, Some("integer")));
        assert_eq!(
            split_detail("Reading schema 3/9: sales"),
            (None, Some("Reading schema 3/9: sales"))
        );
        // A sign is not a count, nor is a number too large to hold.
        assert_eq!(split_detail("+3"), (None, Some("+3")));
        assert_eq!(
            split_detail("99999999999999999999999"),
            (None, Some("99999999999999999999999"))
        );
    }

    #[test]
    fn match_ranges_keep_only_sorted_disjoint_ranges_on_char_boundaries() {
        let label = "çaé_table";
        // "ç" is two bytes: 1..3 starts inside it.
        assert_eq!(
            match_ranges(label, &[5..7, 1..3, 0..2, 0..2, 6..20, 3..3]),
            vec![0..2, 5..7]
        );
        assert!(match_ranges("", &[0..1, 0..0]).is_empty());
    }

    #[test]
    fn a_column_drops_the_key_tags_its_icon_already_shows() {
        let badges = [Badge::ForeignKey, Badge::Unique, Badge::RowSecurity];
        assert_eq!(
            badge_tags(&NodeKind::Column, &badges).collect::<Vec<_>>(),
            ["unique"]
        );
        assert_eq!(
            badge_tags(&NodeKind::Index, &[Badge::PrimaryKey]).collect::<Vec<_>>(),
            ["PK"]
        );
    }

    #[test]
    fn icons_can_be_seen_on_high_contrast() {
        use crate::theme::{contrast, high_contrast_for_test, over, tint_on};
        for (shade, dark) in [(Shade::HighLight, false), (Shade::HighDark, true)] {
            let theme = high_contrast_for_test(dark);
            let grounds = [
                theme.background,
                theme.sidebar,
                theme.list_hover,
                tint_on(theme.background, theme.primary, 0.2, shade),
            ];
            for tone in [
                Tone::Neutral,
                Tone::Primary,
                Tone::Blue,
                Tone::Magenta,
                Tone::Cyan,
                Tone::Green,
                Tone::Yellow,
                Tone::Danger,
            ] {
                for ground in grounds {
                    let r = contrast(
                        over(tone.color(&theme, shade), ground),
                        over(ground, ground),
                    );
                    assert!(r >= 3.0, "{tone:?} on {ground:?}, {shade:?}: {r:.2}");
                }
            }
        }
    }

    #[test]
    fn icon_tints_keep_the_hue_and_are_strong_enough_on_either_background() {
        // The dark pastel blue: hue 205, saturation 0.70, lightness 0.79.
        let pastel = gpui_kit::hsla(205. / 360., 0.70, 0.79, 1.);
        let dark = icon_tint(pastel, true);
        assert_eq!(dark.h, pastel.h);
        assert!(dark.l <= 0.68 && dark.s >= 0.65, "{dark:?}");
        let light = icon_tint(pastel, false);
        assert!(light.l <= 0.46, "{light:?}");
        // A grey stays grey rather than turning red.
        let grey = gpui_kit::hsla(0., 0., 0.6, 1.);
        assert_eq!(icon_tint(grey, true), grey);
    }

    #[test]
    fn primary_and_foreign_key_columns_get_their_own_icons() {
        assert_eq!(
            row_icon(&NodeKind::Column, None, &[Badge::PrimaryKey]),
            (IconName::KeyRound, Tone::Yellow)
        );
        assert_eq!(
            row_icon(&NodeKind::Column, None, &[Badge::ForeignKey]),
            (IconName::Link, Tone::Blue)
        );
        assert_eq!(
            row_icon(&NodeKind::Group(Group::Tables), Some(true), &[]).1,
            Tone::Neutral
        );
        assert_eq!(
            row_icon(&NodeKind::Object(ObjectKind::Table), None, &[]),
            (IconName::Table, Tone::Blue)
        );
    }
}
