//! Workspace: sidebar (schema tree) + tab strip + tab content + status bar.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{
    Disableable as _, Icon, IndexPath, ResizablePanelEvent, ResizableState, Sizable as _,
    WindowExt as _, h_flex, h_resizable, resizable_panel, v_flex,
};
use std::collections::HashMap;
use std::time::Duration;

use gpui_kit::{
    AnyView, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
};
use saveslot_core::{Capabilities, RelationRef};
use saveslot_store::DraftStore;

use crate::actions::*;
use crate::connect::tls_label;
use crate::export::{ExportEvent, ExportStatus, ExportTasks, human_bytes};
use crate::keymap::CTX_WORKSPACE;
use crate::notify::{Notice, Severity, notify};
use crate::profile_connections::ProfileConnections;
use crate::query_tab::{QueryEvent, QueryTab};
use crate::sidebar::{ObjectRef, SchemaSidebar, SidebarEvent};
use crate::source_tab::{SourceTab, SourceTabEvent, fetch_source};
use crate::state::AppState;
use crate::tabs::{SubView, TableTab, TableTabEvent};
use crate::task_manager::TaskManager;
use crate::theme::{env_color, is_dark};

pub enum WorkspaceEvent {
    /// The user disconnected; return to the connection manager.
    Closed,
}

impl EventEmitter<WorkspaceEvent> for Workspace {}

pub enum TabView {
    Table(Box<RelationRef>, Entity<TableTab>),
    Query(Entity<QueryTab>),
    Source(Entity<SourceTab>),
}

/// A tab as the Services window sees it.
#[derive(Clone)]
pub struct TabInfo {
    pub id: u64,
    pub title: String,
    pub is_console: bool,
    pub active: bool,
}

pub struct WorkspaceTab {
    pub id: u64,
    pub title: String,
    pub view: TabView,
    pub dirty: bool,
    /// Console tabs only: the key of the draft saved for it (see `DraftStore`).
    pub draft_slot: Option<i64>,
}

impl WorkspaceTab {
    pub fn object(&self) -> Option<&RelationRef> {
        match &self.view {
            TabView::Table(o, _) => Some(o),
            TabView::Query(_) | TabView::Source(_) => None,
        }
    }

    pub fn table_view(&self) -> Option<&Entity<TableTab>> {
        match &self.view {
            TabView::Table(_, v) => Some(v),
            TabView::Query(_) | TabView::Source(_) => None,
        }
    }

    pub fn query_view(&self) -> Option<&Entity<QueryTab>> {
        match &self.view {
            TabView::Query(v) => Some(v),
            TabView::Table(..) | TabView::Source(_) => None,
        }
    }
}

pub struct Workspace {
    pub conns: Entity<ProfileConnections>,
    pub sidebar: Entity<SchemaSidebar>,
    pub tabs: Vec<WorkspaceTab>,
    pub active: Option<usize>,
    next_tab_id: u64,
    query_counter: usize,
    /// Database switcher: expands + scrolls to the database in the tree.
    db_select: Entity<SelectState<Vec<String>>>,
    db_names: Vec<String>,
    panel_state: Entity<ResizableState>,
    focus: FocusHandle,
    drafts: DraftStore,
    /// Hash of the text last written for each draft slot (unchanged consoles are not rewritten).
    saved_drafts: HashMap<i64, u64>,
    next_draft_slot: i64,
    draft_task: Option<Task<()>>,
    /// How many consoles the last start restored (shown once).
    pub restored_consoles: usize,
    /// The window title last set (avoids touching the platform every frame).
    last_title: String,
    _subs: Vec<Subscription>,
}

impl Workspace {
    pub fn new(
        conns: Entity<ProfileConnections>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let primary = conns.read(cx).primary_database();
        let db_select = cx
            .new(|cx| SelectState::new(vec![primary.clone()], Some(IndexPath::new(0)), window, cx));
        let sidebar = cx.new(|cx| SchemaSidebar::new(conns.clone(), window, cx));
        let panel_state = cx.new(|_| ResizableState::default());

        let mut subs = Vec::new();
        subs.push(cx.observe_in(&conns, window, |this, _, window, cx| {
            this.sync_database_list(window, cx);
            cx.notify();
        }));
        subs.push(cx.subscribe_in(
            &sidebar,
            window,
            |this, _, ev: &SidebarEvent, window, cx| match ev {
                SidebarEvent::Open { target, sub } => {
                    this.open_relation(target.clone(), *sub, window, cx)
                }
                SidebarEvent::SelectStar(t) => {
                    let sql = t.select_star_sql(100);
                    this.new_query_tab(t.database.clone(), Some(sql), window, cx);
                }
                SidebarEvent::Export(t) => {
                    let name = format!("{}.{}", t.schema, t.name);
                    let req = crate::export_dialog::request_for(
                        &this.conns,
                        &t.database,
                        name.clone(),
                        format!("{} {name}, all rows", relation_noun(t)),
                        t.export_all_sql(),
                        cx,
                    );
                    crate::export_dialog::open_export_dialog(req, window, cx);
                }
                SidebarEvent::ShowSource(o) => this.open_source(o.clone(), window, cx),
                SidebarEvent::CopyDdl(o) => this.copy_ddl(o.clone(), window, cx),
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
                        format!(
                            "{} rows, {} written to {}",
                            saveslot_core::group_digits(t.rows() as i64),
                            human_bytes(t.bytes()),
                            t.job.path.display()
                        ),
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
        let manager = TaskManager::global(cx);
        subs.push(cx.observe(&manager, |_, _, cx| cx.notify()));
        subs.push(cx.subscribe_in(
            &db_select,
            window,
            |this, _, ev: &SelectEvent<Vec<String>>, _, cx| {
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
            tabs: Vec::new(),
            active: None,
            next_tab_id: 1,
            query_counter: 0,
            db_select,
            db_names: vec![primary],
            panel_state,
            focus,
            drafts: DraftStore::new(cx.global::<AppState>().db.clone()),
            saved_drafts: HashMap::new(),
            next_draft_slot: 1,
            draft_task: None,
            restored_consoles: 0,
            last_title: String::new(),
            _subs: subs,
        };
        this.sync_database_list(window, cx);
        this.restore_consoles(window, cx);
        this.start_draft_saver(cx);
        this
    }

    fn profile_key(&self, cx: &gpui_kit::App) -> String {
        self.conns.read(cx).profile.id.to_string()
    }

    /// Reopen the consoles (with their text and cursor) that were open when SaveSlot last ended,
    /// whether it quit, crashed or was killed.
    fn restore_consoles(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let drafts = self.drafts.load(&self.profile_key(cx));
        if drafts.is_empty() {
            return;
        }
        for d in &drafts {
            self.next_draft_slot = self.next_draft_slot.max(d.slot + 1);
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
        self.active = Some(0);
        cx.notify();
    }

    /// Write the text of every console that changed (every 2 s, and when SaveSlot quits). An empty
    /// console has nothing to restore, so its draft is removed.
    pub fn save_drafts(&mut self, cx: &mut Context<Self>) {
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
            let result = if text.trim().is_empty() {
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
                Err(e) => tracing::warn!(error = %e, "could not save a console draft"),
            }
        }
    }

    fn start_draft_saver(&mut self, cx: &mut Context<Self>) {
        self.draft_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                if this.update(cx, |w, cx| w.save_drafts(cx)).is_err() {
                    break;
                }
            }
        }));
    }

    fn remember_sidebar_width(&mut self, w: f32, cx: &mut Context<Self>) {
        if w > 1.0 {
            cx.global_mut::<AppState>().settings.state.sidebar_width = Some(w);
        }
    }

    /// Keep the switcher's items in step with the loaded database list.
    fn sync_database_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let names: Vec<String> = self
            .conns
            .read(cx)
            .cache
            .databases
            .data()
            .map(|d| d.iter().map(|d| d.name.clone()).collect())
            .unwrap_or_default();
        if names.is_empty() || names == self.db_names {
            return;
        }
        let primary = self.conns.read(cx).primary_database();
        let ix = names.iter().position(|n| *n == primary).map(IndexPath::new);
        self.db_names = names.clone();
        self.db_select.update(cx, |s, cx| {
            s.set_items(names, window, cx);
            s.set_selected_index(ix, window, cx);
        });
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
        if let Some(ix) = self.tabs.iter().position(|t| t.object() == Some(&target)) {
            if let Some(v) = self.tabs[ix].table_view() {
                v.update(cx, |t, cx| {
                    t.sub = sub;
                    cx.notify();
                });
            }
            self.active = Some(ix);
        } else {
            let id = self.next_tab_id;
            self.next_tab_id += 1;
            let conns = self.conns.clone();
            let view = cx.new(|cx| TableTab::new(target.clone(), sub, conns, id, window, cx));
            self._subs.push(cx.subscribe_in(
                &view,
                window,
                |this, _, ev: &TableTabEvent, window, cx| match ev {
                    TableTabEvent::Open(r) => {
                        this.open_relation(r.clone(), SubView::Data, window, cx)
                    }
                    TableTabEvent::OpenQuery { database, sql } => {
                        this.new_query_tab(database.clone(), Some(sql.clone()), window, cx)
                    }
                },
            ));
            self.tabs.push(WorkspaceTab {
                id,
                title: target.name.clone(),
                view: TabView::Table(Box::new(target), view),
                dirty: false,
                draft_slot: None,
            });
            self.active = Some(self.tabs.len() - 1);
        }
        cx.notify();
    }

    /// Open (or focus) the read-only source tab of a model object.
    fn open_source(&mut self, object: ObjectRef, window: &mut Window, cx: &mut Context<Self>) {
        let title = format!("{} (source)", object.name);
        if let Some(ix) = self.tabs.iter().position(|t| {
            t.title == title && matches!(&t.view, TabView::Source(v) if v.read(cx).is_for(&object))
        }) {
            self.active = Some(ix);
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
                SourceTabEvent::OpenQuery { database, sql } => {
                    this.new_query_tab(database.clone(), Some(sql.clone()), window, cx)
                }
            },
        ));
        self.tabs.push(WorkspaceTab {
            id,
            title,
            view: TabView::Source(view),
            dirty: false,
            draft_slot: None,
        });
        self.active = Some(self.tabs.len() - 1);
        cx.notify();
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
            TabView::Table(..) | TabView::Source(_) => None,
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
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        self.query_counter += 1;
        let title = title.unwrap_or_else(|| format!("Query {}", self.query_counter));
        let conns = self.conns.clone();
        let view = cx.new(|cx| QueryTab::new(conns, id, database, sql, window, cx));
        self._subs.push(
            cx.subscribe_in(
                &view,
                window,
                |this, _, ev: &QueryEvent, window, cx| match ev {
                    QueryEvent::DdlExecuted { database } => {
                        // The sidebar reloads the expanded stale nodes; collapsed ones load when opened.
                        this.conns.update(cx, |c, cx| c.ddl_executed(database, cx));
                    }
                    QueryEvent::OpenInNewTab { database, sql } => {
                        this.new_query_tab(database.clone(), Some(sql.clone()), window, cx)
                    }
                },
            ),
        );
        let focus = view.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self.tabs.push(WorkspaceTab {
            id,
            title,
            view: TabView::Query(view),
            dirty: false,
            draft_slot,
        });
        self.active = Some(self.tabs.len() - 1);
        cx.notify();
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
        let Some(q) = self.tabs.get(ix).and_then(|t| t.query_view().cloned()) else {
            return self.close_tab(ix, cx);
        };
        if !q.read(cx).tx_open() {
            return self.close_tab(ix, cx);
        }
        let (me, id) = (cx.entity(), self.tabs[ix].id);
        let (q_rollback, q_commit, me_commit) = (q.clone(), q.clone(), me.clone());
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (me, q, q_commit, me_commit) = (me.clone(), q_rollback.clone(), q_commit.clone(), me_commit.clone());
            alert
                .title("Open transaction")
                .description(
                    v_flex()
                        .gap_2()
                        .child(Label::new("This tab has an open transaction. Roll it back, or commit it, before closing."))
                        .child(Button::new("commit-and-close").small().label("Commit and close").on_click(move |_, window, cx| {
                            let (q, me) = (q_commit.clone(), me_commit.clone());
                            q.update(cx, |q, cx| q.commit(window, cx));
                            // Close once the commit has finished (the tab reports it through its transaction state).
                            window.close_dialog(cx);
                            cx.spawn(async move |cx| {
                                for _ in 0..100 {
                                    cx.background_executor().timer(Duration::from_millis(50)).await;
                                    if q.read_with(cx, |q, _| !q.is_running() && !q.tx_open()) {
                                        break;
                                    }
                                }
                                me.update(cx, |w, cx| w.close_tab_by_id(id, cx));
                            })
                            .detach();
                        })),
                )
                .ok_text("Rollback")
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    q.update(cx, |q, cx| q.rollback_and_close_session(cx));
                    me.update(cx, |w, cx| w.close_tab_by_id(id, cx));
                    true
                })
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

    pub fn close_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        let closed = self.tabs.remove(ix);
        // Closing a console on purpose discards its draft; quitting or crashing keeps it.
        if let Some(slot) = closed.draft_slot {
            let _ = self.drafts.delete(&self.profile_key(cx), slot);
            self.saved_drafts.remove(&slot);
        }
        // The tab's dedicated data session goes with it.
        self.conns
            .update(cx, |c, cx| c.close_data_session(closed.id, cx));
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
        self.active = Some(to as usize);
        cx.notify();
    }

    pub fn select_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.tabs.len() {
            self.active = Some(ix);
            cx.notify();
        }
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

    #[cfg(test)]
    pub fn pending_changes(&self, cx: &gpui_kit::App) -> usize {
        self.tabs
            .iter()
            .filter_map(|t| t.table_view())
            .map(|v| v.read(cx).data.read(cx).pending_count(cx))
            .sum()
    }

    pub fn disconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(data) = self.first_pending(cx) {
            let me = cx.entity();
            data.update(cx, |d, cx| {
                d.guard_pending(
                    window,
                    cx,
                    std::rc::Rc::new(move |_, _, cx| me.update(cx, |w, cx| w.do_disconnect(cx))),
                );
            });
            return;
        }
        let tx_open = self
            .tabs
            .iter()
            .any(|t| t.query_view().is_some_and(|q| q.read(cx).tx_open()));
        if self.conns.read(cx).busy() || tx_open {
            let me = cx.entity();
            window.open_alert_dialog(cx, move |alert, _, _| {
                let me = me.clone();
                alert
                    .title("Disconnect?")
                    .description("A query is running or a transaction is open. Disconnecting will stop and roll it back.")
                    .ok_text("Disconnect")
                    .show_cancel(true)
                    .on_ok(move |_, _, cx| {
                        me.update(cx, |w, cx| w.do_disconnect(cx));
                        true
                    })
            });
        } else {
            self.do_disconnect(cx);
        }
    }

    /// Disconnect without confirmation.
    #[cfg(test)]
    pub fn disconnect_now(&mut self, cx: &mut Context<Self>) {
        self.do_disconnect(cx);
    }

    fn do_disconnect(&mut self, cx: &mut Context<Self>) {
        self.save_drafts(cx);
        self.conns.update(cx, |c, _| c.close());
        cx.emit(WorkspaceEvent::Closed);
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let c = self.conns.read(cx);
        let info = c.session.info().clone();
        let profile = c.profile.clone();
        let lost = c.lost;
        let reconnecting = c.reconnecting;
        let reconnect_error = c.reconnect_error.clone();
        let sessions = c.session_count();
        let dark = is_dark(cx);
        let sidebar_w = cx.global::<AppState>().sidebar_width();

        // Tab strip: select on click, close with × or middle click, scrolls horizontally on overflow.
        let tabs: Vec<_> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(ix, t)| {
                let active = self.active == Some(ix);
                let mut el = h_flex()
                    .id(("tab", t.id))
                    .gap_1()
                    .px_2()
                    .h(px(30.))
                    .flex_shrink_0()
                    .border_r_1()
                    .border_color(border)
                    .cursor_pointer()
                    .child(
                        Icon::new(if t.query_view().is_some() {
                            IconName::Play
                        } else {
                            IconName::Table
                        })
                        .size_3(),
                    )
                    .child(Label::new(format!(
                        "{}{}",
                        t.title,
                        if t.dirty || t.query_view().is_some_and(|q| q.read(cx).tx_open()) {
                            " ●"
                        } else {
                            ""
                        }
                    )));
                if active {
                    el = el
                        .bg(cx.theme().background)
                        .border_b_2()
                        .border_color(cx.theme().primary);
                } else {
                    el = el.bg(cx.theme().muted).text_color(muted);
                }
                el.on_click(cx.listener(move |this, _, _, cx| this.select_tab(ix, cx)))
                    .on_mouse_up(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| {
                            this.request_close_tab(ix, window, cx)
                        }),
                    )
                    .child(
                        Button::new(("close-tab", t.id))
                            .ghost()
                            .xsmall()
                            .icon(IconName::X)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.request_close_tab(ix, window, cx)
                            })),
                    )
            })
            .collect();
        let strip = h_flex()
            .id("tab-strip")
            .overflow_x_scroll()
            .w_full()
            .bg(cx.theme().muted)
            .children(tabs);

        let mut main = v_flex().size_full().child(strip);
        if lost {
            main = main.child(
                h_flex()
                    .gap_2()
                    .p_3()
                    .bg(cx.theme().danger.opacity(0.15))
                    .child(Icon::new(IconName::TriangleAlert))
                    .child(Label::new("Connection lost"))
                    .child(div().flex_1())
                    .children(reconnect_error.map(|e| Label::new(e).text_color(cx.theme().danger)))
                    .child(
                        Button::new("reconnect")
                            .primary()
                            .small()
                            .label(if reconnecting {
                                "Reconnecting…"
                            } else {
                                "Reconnect"
                            })
                            .disabled(reconnecting)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.conns.update(cx, |c, cx| c.reconnect(cx));
                            })),
                    ),
            );
        }
        let content: gpui_kit::AnyElement = match self.active.and_then(|a| self.tabs.get(a)) {
            Some(t) => match &t.view {
                TabView::Table(_, v) => AnyView::from(v.clone()).into_any_element(),
                TabView::Query(v) => AnyView::from(v.clone()).into_any_element(),
                TabView::Source(v) => AnyView::from(v.clone()).into_any_element(),
            },
            None => div()
                .p_6()
                .child(
                    Label::new("Open a table or view from the sidebar (double-click or Enter).")
                        .text_color(muted),
                )
                .into_any_element(),
        };
        main = main.child(div().flex_1().child(content));

        // Status bar: engine + version, user@database (or the file), TLS, session count, read-only
        // badge, env tint.
        let mut status = StatusBar::new().left(Label::new(format!(
            "{} {}",
            info.engine.display_name(),
            info.server_version
        )));
        status = if info.capabilities.contains(Capabilities::LOCAL_FILE) {
            status.left(Label::new(profile.summary()))
        } else {
            status
                .left(Label::new(format!(
                    "{}@{}",
                    info.current_user, info.current_database
                )))
                .left(Label::new(tls_label(info.tls)))
        };
        status = status.right({
            let (conns, ws) = (self.conns.clone(), cx.entity().downgrade());
            Button::new("services")
                .ghost()
                .xsmall()
                .label(crate::i18n::t!("services-sessions", count = sessions))
                .on_click(move |_, window, cx| {
                    crate::services::open_services(conns.clone(), ws.clone(), window, cx)
                })
        });
        let (active, total_tasks, fraction) = {
            let t = TaskManager::global(cx).read(cx);
            (t.active(), t.tasks().len(), t.aggregate_fraction())
        };
        if total_tasks > 0 {
            status = status.right(
                Button::new("tasks")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Download)
                    .label(if active > 0 {
                        let pct = fraction
                            .map(|f| format!(", {:.0}%", f * 100.0))
                            .unwrap_or_default();
                        format!(
                            "{}{pct}",
                            crate::i18n::t!("tasks-status-bar", count = active)
                        )
                    } else {
                        crate::i18n::t!("tasks-status-bar-idle")
                    })
                    .on_click(|_, window, cx| crate::task_list::open_task_list(window, cx)),
            );
        }
        if info.read_only {
            status = status.right(
                h_flex()
                    .gap_1()
                    .child(Icon::new(IconName::Lock))
                    .child(Label::new("Read-only")),
            );
        }
        let mut status_wrap = div().w_full().child(status);
        if let Some(tint) = env_color(profile.color, dark) {
            status_wrap = status_wrap
                .border_t_2()
                .border_color(tint)
                .bg(tint.opacity(0.10));
        }
        // Window title: active tab, connection, database.
        let title = format!(
            "{} — {} · {} — SaveSlot",
            self.active
                .and_then(|i| self.tabs.get(i))
                .map_or("No tab open", |t| t.title.as_str()),
            profile.name,
            info.current_database
        );
        if self.last_title != title {
            window.set_window_title(&title);
            self.last_title = title;
        }

        v_flex()
            .id("workspace")
            .key_context(CTX_WORKSPACE)
            .track_focus(&self.focus)
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .on_action(cx.listener(|this, _: &Disconnect, window, cx| this.disconnect(window, cx)))
            .on_action(
                cx.listener(|this, _: &BackToConnections, window, cx| this.disconnect(window, cx)),
            )
            .on_action(cx.listener(|this, _: &Reconnect, _, cx| {
                this.conns.update(cx, |c, cx| c.reconnect(cx));
            }))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                this.request_close_active_tab(window, cx)
            }))
            .on_action(cx.listener(|this, _: &NewQueryTab, window, cx| {
                this.new_default_query_tab(window, cx)
            }))
            .on_action(cx.listener(|this, _: &MoveTabLeft, _, cx| this.move_active_tab(-1, cx)))
            .on_action(cx.listener(|this, _: &MoveTabRight, _, cx| this.move_active_tab(1, cx)))
            .on_action(cx.listener(|this, _: &FocusSidebarFilter, window, cx| {
                this.sidebar.update(cx, |s, cx| s.focus_filter(window, cx));
            }))
            .child(
                h_flex()
                    .gap_2()
                    .p_2()
                    .border_b_1()
                    .border_color(border)
                    .child(Icon::new(IconName::Server))
                    .child(Label::new(profile.name.clone()))
                    .child(div().w(px(220.)).child(Select::new(&self.db_select)))
                    .child(div().flex_1())
                    .child(
                        Button::new("new-query")
                            .small()
                            .icon(IconName::Plus)
                            .label("New query")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.new_default_query_tab(window, cx)
                            })),
                    )
                    .child(
                        Button::new("shortcuts")
                            .small()
                            .ghost()
                            .label("Shortcuts")
                            .on_click(|_, window, cx| crate::help::open_shortcuts(window, cx)),
                    )
                    .child(
                        Button::new("settings")
                            .small()
                            .ghost()
                            .label("Settings")
                            .on_click(|_, window, cx| {
                                crate::settings_view::open_settings(window, cx)
                            }),
                    )
                    .child(
                        Button::new("disconnect")
                            .small()
                            .label("Disconnect")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.disconnect(window, cx)),
                            ),
                    ),
            )
            .child(
                div().flex_1().child(
                    h_resizable("workspace-split")
                        .with_state(&self.panel_state)
                        .child(
                            resizable_panel()
                                .size(px(sidebar_w))
                                .child(self.sidebar.clone()),
                        )
                        .child(resizable_panel().child(main)),
                ),
            )
            .child(status_wrap)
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
