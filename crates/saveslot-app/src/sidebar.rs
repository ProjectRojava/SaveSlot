//! Explorer sidebar: filterable tree of the data source's databases → schemas → kind groups →
//! objects → children, built from the object model (ADR-019).
//!
//! The tree is a flat list of [`ExplorerRow`]s (built by `saveslot_model::build_data_source`)
//! rendered with a virtualised `uniform_list`: the documented fallback to GPUI Kit's `Tree`, because
//! we need lazy-load hooks, badges and per-row context menus, and a flat model keeps expansion
//! state stable across refreshes. Opening a database loads its model (the local cache first, then
//! the server); the sidebar never queries the server itself.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, ClickEvent, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    Focusable, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render,
    ScrollStrategy, StatefulInteractiveElement as _, Styled as _, Subscription,
    UniformListScrollHandle, Window, div, px, uniform_list,
};
use saveslot_core::{RelationRef, dialect_for};
use saveslot_model::{
    Badge, DbState, ExplorerOptions, ExplorerRow, Group, NodeKind, ObjectId, ObjectKind, SortBy,
    build_data_source, database_id, group_node_id, relation_kind_of, schema_node_id,
};

use crate::actions::*;
use crate::keymap::CTX_SIDEBAR;
use crate::profile_connections::{ModelPhase, ProfileConnections};
use crate::state::AppState;
use crate::tabs::SubView;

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
    Open {
        target: RelationRef,
        sub: SubView,
    },
    /// `SELECT * …` in a new query tab (wired in Phase 4).
    SelectStar(RelationRef),
    /// Export the whole table or view.
    Export(RelationRef),
    /// Open the object's source (DDL) in a read-only tab.
    ShowSource(ObjectRef),
    /// Put the object's DDL on the clipboard.
    CopyDdl(ObjectRef),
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
    filter: Entity<InputState>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl SchemaSidebar {
    pub fn new(
        conns: Entity<ProfileConnections>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter (Ctrl+F)"));
        let s1 = cx.subscribe(&filter, |this: &mut Self, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                this.rebuild(cx);
            }
        });
        let s2 = cx.observe(&conns, |this, _, cx| this.rebuild(cx));
        let favorites = load_favorites(&conns, cx);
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
            filter,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            _subs: vec![s1, s2],
        };
        this.bootstrap(cx);
        this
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
        self.rows = Rc::new(rows);
        cx.notify();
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
        if let Some(target) = self.relation_of(&row) {
            cx.emit(SidebarEvent::Open {
                target,
                sub: SubView::Data,
            });
        } else if let Some(o) = self.object_ref(&row)
            && !o.kind.is_relation()
        {
            cx.emit(SidebarEvent::ShowSource(o));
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
            c.ddl_executed(db, cx);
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

    fn relation_of(&self, row: &ExplorerRow) -> Option<RelationRef> {
        let o = self.object_ref(row)?;
        Some(RelationRef {
            database: o.database,
            schema: o.schema,
            name: o.name,
            kind: relation_kind_of(o.kind)?,
        })
    }

    fn selected_target(&self) -> Option<RelationRef> {
        self.selected_row().and_then(|r| self.relation_of(&r))
    }

    fn open_selected(&mut self, sub: SubView, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_target() {
            cx.emit(SidebarEvent::Open { target, sub });
        }
    }

    fn copy(&mut self, text: Option<String>, cx: &mut Context<Self>) {
        if let Some(t) = text {
            cx.write_to_clipboard(ClipboardItem::new_string(t));
        }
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

fn row_icon(kind: &NodeKind, expanded: Option<bool>) -> IconName {
    match kind {
        NodeKind::SystemFolder | NodeKind::Group(_) | NodeKind::Section(_) => IconName::Folder,
        NodeKind::SharedGroup => IconName::Server,
        NodeKind::Favorites => IconName::Star,
        NodeKind::Database => IconName::Database,
        NodeKind::Schema { .. } => {
            if expanded == Some(true) {
                IconName::FolderOpen
            } else {
                IconName::Folder
            }
        }
        NodeKind::Object(k) | NodeKind::Shared(k) => match k {
            ObjectKind::Table | ObjectKind::VirtualTable => IconName::Table,
            ObjectKind::PartitionedTable => IconName::Table2,
            ObjectKind::View => IconName::Eye,
            ObjectKind::MaterializedView => IconName::Layers,
            ObjectKind::ForeignTable => IconName::Server,
            ObjectKind::Sequence => IconName::Link,
            _ => IconName::Info,
        },
        NodeKind::Partition => IconName::Table,
        NodeKind::Column | NodeKind::Index | NodeKind::Constraint(_) | NodeKind::Trigger => {
            IconName::Info
        }
        NodeKind::Spinner => IconName::Loader,
        NodeKind::Error { .. } => IconName::TriangleAlert,
        NodeKind::Hint => IconName::Info,
    }
}

fn badge_text(badges: &[Badge]) -> String {
    badges
        .iter()
        .map(|b| b.label())
        .collect::<Vec<_>>()
        .join(" · ")
}

fn render_row(
    row: &ExplorerRow,
    selected: bool,
    view: &Entity<SchemaSidebar>,
    cx: &App,
) -> gpui_kit::AnyElement {
    let theme = cx.theme();
    let (muted, danger, accent, fg) = (
        theme.muted_foreground,
        theme.danger,
        theme.accent,
        theme.foreground,
    );
    let id = row.id.clone();
    let mut base = h_flex()
        .id(gpui_kit::SharedString::from(row.id.clone()))
        .h(px(26.))
        .w_full()
        .gap_1()
        .pl(px(6. + row.depth as f32 * 14.))
        .pr_2()
        .cursor_pointer();
    if selected {
        base = base.bg(accent);
    }
    // Chevron column keeps labels aligned for leaves.
    let chevron: gpui_kit::AnyElement = match row.expanded {
        Some(true) => Icon::new(IconName::ChevronDown)
            .size_3()
            .text_color(muted)
            .into_any_element(),
        Some(false) => Icon::new(IconName::ChevronRight)
            .size_3()
            .text_color(muted)
            .into_any_element(),
        None => div().w(px(12.)).into_any_element(),
    };
    let icon: gpui_kit::AnyElement = if matches!(row.kind, NodeKind::Spinner) {
        Spinner::new().into_any_element()
    } else {
        let mut i = Icon::new(row_icon(&row.kind, row.expanded)).size_4();
        if matches!(row.kind, NodeKind::Error { .. }) {
            i = i.text_color(danger);
        }
        i.into_any_element()
    };
    // Label with the filter match highlighted.
    let label: gpui_kit::AnyElement = match row.highlight.first() {
        Some(r)
            if r.end <= row.label.len()
                && r.start < r.end
                && row.label.is_char_boundary(r.start)
                && row.label.is_char_boundary(r.end) =>
        {
            h_flex()
                .child(Label::new(row.label[..r.start].to_owned()))
                .child(
                    div()
                        .bg(theme.warning.opacity(0.35))
                        .child(Label::new(row.label[r.clone()].to_owned())),
                )
                .child(Label::new(row.label[r.end..].to_owned()))
                .into_any_element()
        }
        _ => {
            let l = Label::new(row.label.clone());
            match &row.kind {
                NodeKind::Error { .. } => l.text_color(danger).into_any_element(),
                NodeKind::Hint | NodeKind::Spinner => l.text_color(muted).into_any_element(),
                NodeKind::Schema { system: true } => l.text_color(muted).into_any_element(),
                _ => l.text_color(fg).into_any_element(),
            }
        }
    };
    let mut el = base.child(chevron).child(icon).child(label);
    if let Some(d) = &row.detail {
        el = el.child(Label::new(d.clone()).text_color(muted).text_size(px(11.)));
    }
    el = el.child(div().flex_1());
    if !row.badges.is_empty() {
        el = el.child(
            Label::new(badge_text(&row.badges))
                .text_color(muted)
                .text_size(px(11.)),
        );
    }
    if row.favorite {
        el = el.child(Icon::new(IconName::Star).size_3().text_color(accent));
    }
    if row.lock {
        el = el.child(Icon::new(IconName::Lock).size_3().text_color(muted));
    }
    if matches!(row.kind, NodeKind::Error { .. }) {
        el = el.child(Label::new("Retry").text_color(accent).text_size(px(11.)));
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
    .context_menu(|menu, _, _| {
        menu.menu("Open data", Box::new(OpenData))
            .menu("Open structure", Box::new(OpenStructure))
            .menu("View source", Box::new(ShowSource))
            .menu("Copy DDL", Box::new(CopyDdl))
            .menu("Copy name", Box::new(CopyName))
            .menu("Copy qualified name", Box::new(CopyQualifiedName))
            .menu("SELECT * in new query tab", Box::new(SelectStarQuery))
            .menu("Add to or remove from favorites", Box::new(ToggleFavorite))
            .menu("Export…", Box::new(ExportRelation))
            .menu("Refresh", Box::new(Refresh))
    })
    .into_any_element()
}

impl Render for SchemaSidebar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let rows = self.rows.clone();
        let selected = self.selected.clone();
        let theme = cx.theme();
        let border = theme.border;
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
        .flex_1();

        v_flex()
            .id("schema-sidebar")
            .key_context(CTX_SIDEBAR)
            .track_focus(&self.focus)
            .size_full()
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
                let t = this.selected_target().map(|t| t.qualified());
                this.copy(t, cx)
            }))
            .on_action(cx.listener(|this, _: &ExportRelation, _, cx| {
                if let Some(t) = this.selected_target() {
                    cx.emit(SidebarEvent::Export(t));
                }
            }))
            .on_action(cx.listener(|this, _: &SelectStarQuery, _, cx| {
                if let Some(t) = this.selected_target() {
                    cx.emit(SidebarEvent::SelectStar(t));
                }
            }))
            .on_action(cx.listener(|this, _: &ShowSource, _, cx| {
                if let Some(o) = this.selected_row().and_then(|r| this.object_ref(&r)) {
                    cx.emit(SidebarEvent::ShowSource(o));
                }
            }))
            .on_action(cx.listener(|this, _: &CopyDdl, _, cx| {
                if let Some(o) = this.selected_row().and_then(|r| this.object_ref(&r)) {
                    cx.emit(SidebarEvent::CopyDdl(o));
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleFavorite, _, cx| this.toggle_favorite(cx)))
            .child(
                h_flex()
                    .gap_1()
                    .p_2()
                    .border_b_1()
                    .border_color(border)
                    .child(div().flex_1().child(Input::new(&self.filter)))
                    .child(self.view_toggle(
                        "sidebar-system",
                        IconName::Eye,
                        "Show system objects",
                        self.show_system,
                        |this, cx| this.set_show_system(!this.show_system, cx),
                        cx,
                    ))
                    .child(self.view_toggle(
                        "sidebar-empty",
                        IconName::FolderOpen,
                        "Show empty groups",
                        !self.hide_empty_groups,
                        |this, cx| {
                            this.hide_empty_groups = !this.hide_empty_groups;
                            this.rebuild(cx);
                        },
                        cx,
                    ))
                    .child(self.view_toggle(
                        "sidebar-sort",
                        IconName::Layers,
                        "Sort by kind instead of by name",
                        self.sort == SortBy::Kind,
                        |this, cx| {
                            this.sort = match this.sort {
                                SortBy::Name => SortBy::Kind,
                                SortBy::Kind => SortBy::Name,
                            };
                            this.rebuild(cx);
                        },
                        cx,
                    ))
                    .child(
                        Button::new("sidebar-refresh")
                            .small()
                            .ghost()
                            .icon(IconName::RefreshCw)
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    ),
            )
            .child(list)
    }
}

impl SchemaSidebar {
    /// An icon button that is highlighted while its view option is on.
    fn view_toggle(
        &self,
        id: &'static str,
        icon: IconName,
        tip: &'static str,
        on: bool,
        action: fn(&mut Self, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let b = Button::new(id)
            .small()
            .icon(icon)
            .tooltip(tip)
            .on_click(cx.listener(move |this, _, _, cx| action(this, cx)));
        if on { b.primary() } else { b.ghost() }
    }

    pub fn focus_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let h = self.filter.read(cx).focus_handle(cx);
        window.focus(&h, cx);
    }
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
