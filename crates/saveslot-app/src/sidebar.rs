//! Schema sidebar: filterable, lazily loaded tree of databases → schemas → relations.
//!
//! The tree is a flattened list of [`TreeRow`]s (built by `saveslot_core::build_rows`) rendered
//! with a virtualised `uniform_list`. This is the documented fallback to GPUI Kit's `Tree`: we
//! need lazy-load hooks, badges and per-row context menus, and a flat model keeps expansion state
//! trivially stable across refreshes.

use std::collections::HashSet;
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
use saveslot_core::{
    RelationKind, RelationRef, RowKind, TreeOptions, TreeRow, build_rows, db_id, group_id,
    schema_id,
};

use crate::actions::*;
use crate::keymap::CTX_SIDEBAR;
use crate::profile_connections::ProfileConnections;
use crate::tabs::SubView;

pub enum SidebarEvent {
    Open {
        target: RelationRef,
        sub: SubView,
    },
    /// `SELECT * …` in a new query tab (wired in Phase 4).
    SelectStar(RelationRef),
    /// Export the whole table or view.
    Export(RelationRef),
}

impl EventEmitter<SidebarEvent> for SchemaSidebar {}

pub struct SchemaSidebar {
    pub conns: Entity<ProfileConnections>,
    pub expanded: HashSet<String>,
    pub selected: Option<String>,
    pub rows: Rc<Vec<TreeRow>>,
    pub show_system_inline: bool,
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
        let mut this = Self {
            conns,
            expanded: HashSet::new(),
            selected: None,
            rows: Rc::new(Vec::new()),
            show_system_inline: false,
            filter,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            _subs: vec![s1, s2],
        };
        this.bootstrap(cx);
        this
    }

    /// Initial state: the default database expanded, with its default schema (`public`, SQLite's
    /// `main`) open.
    fn bootstrap(&mut self, cx: &mut Context<Self>) {
        let (db, schema) = {
            let c = self.conns.read(cx);
            let engine = c.session.info().engine;
            (
                c.primary_database(),
                saveslot_core::dialect_for(engine).default_schema(),
            )
        };
        self.expanded.insert(db_id(&db));
        self.conns.update(cx, |c, cx| {
            c.load_databases(false, cx);
            c.load_schemas(&db, false, cx);
            c.load_relations(&db, schema, false, cx);
        });
        self.expanded.insert(schema_id(&db, schema));
        self.expanded
            .insert(group_id(&db, schema, saveslot_core::RelationGroup::Tables));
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

    /// Recompute the visible rows; also kicks off loads for expanded nodes that are stale.
    pub fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.load_expanded(cx);
        let filter = self.filter_text(cx);
        let rows = {
            let c = self.conns.read(cx);
            let pinned = c.primary_database();
            build_rows(
                &c.cache,
                &TreeOptions {
                    expanded: &self.expanded,
                    filter: &filter,
                    show_system_inline: self.show_system_inline,
                    pinned_db: Some(&pinned),
                },
            )
        };
        self.rows = Rc::new(rows);
        cx.notify();
    }

    /// Load (or reload, when stale) every expanded node whose data is missing.
    fn load_expanded(&mut self, cx: &mut Context<Self>) {
        let expanded: Vec<String> = self.expanded.iter().cloned().collect();
        let (dbs, schemas): (Vec<String>, Vec<(String, String)>) = {
            let c = self.conns.read(cx);
            let dbs = c
                .cache
                .databases
                .data()
                .map(|d| d.iter().map(|d| d.name.clone()).collect::<Vec<_>>())
                .unwrap_or_default();
            let mut schemas = Vec::new();
            for db in &dbs {
                if let Some(dc) = c.cache.per_db.get(db)
                    && let Some(list) = dc.schemas.data()
                {
                    for s in list {
                        schemas.push((db.clone(), s.name.clone()));
                    }
                }
            }
            (dbs, schemas)
        };
        let want_db: Vec<String> = dbs
            .iter()
            .filter(|d| expanded.contains(&db_id(d)))
            .cloned()
            .collect();
        let want_schema: Vec<(String, String)> = schemas
            .into_iter()
            .filter(|(d, s)| expanded.contains(&schema_id(d, s)))
            .collect();
        let stale_dbs = self.conns.read(cx).cache.databases.needs_load();
        if want_db.is_empty() && want_schema.is_empty() && !stale_dbs {
            return;
        }
        self.conns.update(cx, |c, cx| {
            if stale_dbs && !matches!(c.cache.databases, saveslot_core::Load::Unloaded) {
                c.load_databases(false, cx);
            }
            for db in &want_db {
                c.load_schemas(db, false, cx);
            }
            for (db, s) in &want_schema {
                c.load_relations(db, s, false, cx);
            }
        });
    }

    // ---- expansion / selection ---------------------------------------------------------------

    pub fn toggle(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.expanded.remove(id) {
            self.expanded.insert(id.to_owned());
            // Expanding a database/schema starts its load right away.
            if let Some(row) = self.rows.iter().find(|r| r.id == id).cloned() {
                match (&row.kind, &row.db, &row.schema) {
                    (RowKind::Database { .. }, Some(db), _) => {
                        self.conns.update(cx, |c, cx| c.load_schemas(db, false, cx))
                    }
                    (RowKind::Schema { .. }, Some(db), Some(s)) => self
                        .conns
                        .update(cx, |c, cx| c.load_relations(db, s, false, cx)),
                    _ => {}
                }
            }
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

    fn selected_row(&self) -> Option<TreeRow> {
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
        let id = db_id(db);
        self.filter.update(cx, |_, _| {});
        self.expanded.insert(id.clone());
        self.conns.update(cx, |c, cx| c.load_schemas(db, false, cx));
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
        match row.kind {
            RowKind::Relation(_) | RowKind::Partition(_) => {
                if clicks >= 2 {
                    self.activate(cx);
                }
            }
            RowKind::Error { retry_of } => self.retry(&retry_of, cx),
            RowKind::Spinner | RowKind::Hint => {}
            _ => {
                if row.expanded.is_some() {
                    self.toggle(&id, cx);
                }
            }
        }
    }

    /// Enter / double click: open a relation, or toggle a container.
    pub fn activate(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row() else {
            return;
        };
        match (&row.kind, row.target.clone()) {
            (RowKind::Relation(_) | RowKind::Partition(_), Some(target)) => {
                cx.emit(SidebarEvent::Open {
                    target,
                    sub: SubView::Data,
                });
            }
            _ if row.expanded.is_some() => self.toggle(&row.id, cx),
            _ => {}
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
        let Some(parent) = self.rows.iter().find(|r| r.id == parent_id).cloned() else {
            self.conns.update(cx, |c, cx| c.load_databases(true, cx));
            return;
        };
        self.refresh_row(&parent, cx);
    }

    // ---- refresh -----------------------------------------------------------------------------

    fn refresh_row(&mut self, row: &TreeRow, cx: &mut Context<Self>) {
        let row = row.clone();
        match (&row.db, &row.schema) {
            (Some(db), Some(schema)) => {
                self.conns
                    .update(cx, |c, cx| c.load_relations(db, schema, true, cx));
            }
            (Some(db), None) => self.refresh_database(db, cx),
            _ => {
                self.conns.update(cx, |c, cx| c.load_databases(true, cx));
            }
        }
    }

    /// Reload a database's schemas and every expanded schema in it.
    pub fn refresh_database(&mut self, db: &str, cx: &mut Context<Self>) {
        let expanded: Vec<String> = self.expanded.iter().cloned().collect();
        self.conns.update(cx, |c, cx| {
            c.ddl_executed(db, cx);
            c.load_schemas(db, true, cx);
            let schemas: Vec<String> = c
                .cache
                .db(db)
                .relations
                .keys()
                .filter(|s| expanded.contains(&schema_id(db, s)))
                .cloned()
                .collect();
            for s in schemas {
                c.load_relations(db, &s, true, cx);
            }
        });
    }

    /// `F5`: refresh the selected node, or the current database when nothing is selected.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        match self.selected_row() {
            Some(row) => self.refresh_row(&row, cx),
            None => {
                let db = self.conns.read(cx).primary_database();
                self.refresh_database(&db, cx);
            }
        }
    }

    // ---- context menu / clipboard ------------------------------------------------------------

    fn selected_target(&self) -> Option<RelationRef> {
        self.selected_row().and_then(|r| r.target)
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
}

impl Focusable for SchemaSidebar {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn row_icon(kind: &RowKind, expanded: Option<bool>) -> IconName {
    match kind {
        RowKind::SystemFolder | RowKind::Group(_) => IconName::Folder,
        RowKind::Database { .. } => IconName::Database,
        RowKind::Schema { .. } => {
            if expanded == Some(true) {
                IconName::FolderOpen
            } else {
                IconName::Folder
            }
        }
        RowKind::Relation(k) | RowKind::Partition(k) => match k {
            RelationKind::Table => IconName::Table,
            RelationKind::PartitionedTable => IconName::Table2,
            RelationKind::View => IconName::Eye,
            RelationKind::MaterializedView => IconName::Layers,
            RelationKind::ForeignTable => IconName::Server,
            RelationKind::VirtualTable => IconName::Table,
        },
        RowKind::Spinner => IconName::Loader,
        RowKind::Error { .. } => IconName::TriangleAlert,
        RowKind::Hint => IconName::Info,
    }
}

fn render_row(
    row: &TreeRow,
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
    let icon: gpui_kit::AnyElement = if matches!(row.kind, RowKind::Spinner) {
        Spinner::new().into_any_element()
    } else {
        let mut i = Icon::new(row_icon(&row.kind, row.expanded)).size_4();
        if matches!(row.kind, RowKind::Error { .. }) {
            i = i.text_color(danger);
        }
        i.into_any_element()
    };
    // Label with the filter match highlighted.
    let label: gpui_kit::AnyElement = match row.highlight.first() {
        Some(r) if r.end <= row.label.len() && r.start < r.end => h_flex()
            .child(Label::new(row.label[..r.start].to_owned()))
            .child(
                div()
                    .bg(theme.warning.opacity(0.35))
                    .child(Label::new(row.label[r.clone()].to_owned())),
            )
            .child(Label::new(row.label[r.end..].to_owned()))
            .into_any_element(),
        _ => {
            let l = Label::new(row.label.clone());
            match &row.kind {
                RowKind::Error { .. } => l.text_color(danger).into_any_element(),
                RowKind::Hint | RowKind::Spinner => l.text_color(muted).into_any_element(),
                RowKind::Database { system: true } | RowKind::Schema { system: true } => {
                    l.text_color(muted).into_any_element()
                }
                _ => l.text_color(fg).into_any_element(),
            }
        }
    };
    let mut el = base
        .child(chevron)
        .child(icon)
        .child(label)
        .child(div().flex_1());
    if row.lock {
        el = el.child(Icon::new(IconName::Lock).size_3().text_color(muted));
    }
    if let Some(b) = &row.badge {
        el = el.child(Label::new(b.clone()).text_color(muted).text_size(px(11.)));
    }
    if matches!(row.kind, RowKind::Error { .. }) {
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
            .menu("Copy name", Box::new(CopyName))
            .menu("Copy qualified name", Box::new(CopyQualifiedName))
            .menu("SELECT * in new query tab", Box::new(SelectStarQuery))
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
                let t = this
                    .selected_row()
                    .map(|r| r.target.map_or(r.label, |t| t.name));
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
            .child(
                h_flex()
                    .gap_1()
                    .p_2()
                    .border_b_1()
                    .border_color(border)
                    .child(div().flex_1().child(Input::new(&self.filter)))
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
    pub fn focus_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let h = self.filter.read(cx).focus_handle(cx);
        window.focus(&h, cx);
    }
}

/// Id of the nearest preceding row with a smaller depth.
fn parent_of(rows: &[TreeRow], id: &str) -> Option<String> {
    let ix = rows.iter().position(|r| r.id == id)?;
    let depth = rows[ix].depth;
    rows[..ix]
        .iter()
        .rev()
        .find(|r| r.depth < depth)
        .map(|r| r.id.clone())
}
