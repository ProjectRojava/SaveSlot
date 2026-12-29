//! The Data sub-view of a table tab: filter bar, grid, status line, copy and inspector.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{EditorState, InputEvent};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::table::{DataTable, TableEvent, TableState};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{
    Disableable as _, Icon, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, Window, div, px,
};
use saveslot_core::keymap::Area;
use saveslot_core::timing::ActionTag;
use saveslot_core::{CellRange, RelationRef, ValueFilter, ValueOp, format_range};
use saveslot_pg::SessionHandle;
use saveslot_store::{ColumnLayouts, FilterHistory};

mod bulk;
mod columns;
mod edit;
mod fk;
pub use fk::{DataTabEvent, detail_tab_id};
mod filter_editor;

use crate::actions::*;
use crate::grid::{
    AggregatePanel, AltView, GridView, PagedTableDelegate, PanelInput, QuickFilterBar,
    QuickFilterEvent, StatusInfo, TotalRows, ViewRows, view_switcher,
};
use crate::i18n::t;
use crate::inspector::Inspector;
use crate::keymap::{CTX_DATA_FILTER, CTX_DATA_GRID, Keymap, context_of, shown};
use crate::notify::{Notice, Severity, notify};
use crate::profile_connections::ProfileConnections;
use crate::state::AppState;
use crate::ui;
use saveslot_core::extract::CopyAs;

enum Phase {
    Loading,
    Ready(Entity<TableState<PagedTableDelegate>>),
    Failed(SharedString),
}

pub struct DataTab {
    conns: Entity<ProfileConnections>,
    tab_id: u64,
    pub object: RelationRef,
    phase: Phase,
    session: Option<SessionHandle>,
    filter: Entity<EditorState>,
    /// A condition on this table, for the empty filter bar.
    filter_example: Option<String>,
    /// What the filter bar completes and colours from, once the session (and so the engine) is
    /// known.
    filter_provider: Option<std::rc::Rc<filter_editor::BarProvider>>,
    /// The text of each bar last analysed and its first problem; the bar may have been set since
    /// (a recent filter chip), so the line under the bars shows it only while the text matches.
    filter_problem: Option<(String, String)>,
    order_problem: Option<(String, String)>,
    /// The `ORDER BY` bar: the grid's sort as text, kept in step with header clicks.
    order_input: Entity<EditorState>,
    order_provider: Option<std::rc::Rc<filter_editor::BarProvider>>,
    /// The sort the `ORDER BY` bar last showed, to refresh its text only when the order changed.
    shown_order: Vec<(String, saveslot_core::Dir)>,
    /// Why the `ORDER BY` bar's text was not applied.
    order_error: Option<String>,
    /// The picker of keys pointing at this table is open (Show referencing rows).
    referencing_picker: bool,
    /// The tab foreign-key navigation came from, for the back button.
    came_from: Option<fk::CameFrom>,
    /// The detail split below the grid (referencing rows following the selection).
    detail: Option<fk::Detail>,
    /// The view shown instead of the grid (Phase 12f), with its snapshot of rows.
    view: GridView,
    alt: Option<Entity<AltView>>,
    /// Figures for the selected range (Phase 12f).
    aggregates: Entity<AggregatePanel>,
    /// Navigation filters that arrived before the grid existed; applied before its first page.
    pending_value_filters: Option<Vec<ValueFilter>>,
    /// The open quick filter bar (one column at a time) and its subscription.
    quick: Option<(Entity<QuickFilterBar>, Subscription)>,
    applied_filter: String,
    show_recent: bool,
    /// This table's filter history (`saveslot.db`), most recent first; read once, then kept in
    /// step with each applied filter so rendering never queries the store.
    recent_filters: Vec<String>,
    count_task: Option<Task<()>>,
    counting: bool,
    key: String,
    focus: FocusHandle,
    init_task: Option<Task<()>>,
    /// Describing the table again after it failed (Retry on the read-only bar).
    describe_task: Option<Task<()>>,
    /// Subscription to the in-cell editor while a cell is being edited.
    edit_sub: Option<Subscription>,
    /// Auto-submit (Phase 12h): each finished row change is applied on its own. Off by default.
    auto_submit: bool,
    /// The find bar (Phase 12i), while open.
    find: Option<columns::FindBar>,
    /// The format dialog last opened, for tests to drive.
    #[cfg(test)]
    format_dialog: Option<Entity<columns::FormatDialog>>,
    /// The paste mapping dialog last opened, for tests to drive.
    #[cfg(test)]
    paste_mapping: Option<Entity<bulk::PasteMapping>>,
    /// Labels of the enum types among the columns, by type oid (the value editor's dropdown).
    enum_labels: std::collections::BTreeMap<u32, Vec<String>>,
    /// The value editor last opened, for tests to drive.
    #[cfg(test)]
    value_editor: Option<Entity<crate::value_editor::ValueEditor>>,
    review_sub: Option<Subscription>,
    notified_read_only: bool,
    applying: bool,
    apply_task: Option<Task<()>>,
    /// The action of the apply or submit in flight: its re-read is a step of it (ADR-080).
    apply_action: Option<ActionTag>,
    /// The action of opening this tab, until the grid takes it for its first pages.
    open_action: Option<ActionTag>,
    last_apply: Option<saveslot_core::ApplyOutcome>,
    /// The "Changes applied" confirmation on display: its number, so each apply replays the
    /// animation, and the timer that takes it away.
    saved: Option<usize>,
    saved_count: usize,
    saved_clear: Option<Task<()>>,
    last_edit_error: Option<String>,
    _subs: Vec<Subscription>,
}

impl DataTab {
    pub fn new(
        conns: Entity<ProfileConnections>,
        tab_id: u64,
        object: RelationRef,
        open: Option<ActionTag>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = filter_editor::new_bar(filter_placeholder(None, cx), window, cx);
        let sub = cx.subscribe_in(
            &filter,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => this.apply_filter(window, cx),
                InputEvent::Change => this.bar_edited(true, window, cx),
                _ => {}
            },
        );
        let order_input = filter_editor::new_bar("ORDER BY …  (Enter)".into(), window, cx);
        let order_sub = cx.subscribe_in(
            &order_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => this.apply_order(window, cx),
                InputEvent::Change => this.bar_edited(false, window, cx),
                _ => {}
            },
        );
        let keys_sub = cx.observe_global_in::<Keymap>(window, Self::show_filter_placeholder);
        let profile_id = conns.read(cx).profile.id;
        let key = format!(
            "{profile_id}/{}/{}.{}",
            object.database, object.schema, object.name
        );
        let mut this = Self {
            conns,
            tab_id,
            object,
            phase: Phase::Loading,
            session: None,
            filter,
            filter_example: None,
            filter_provider: None,
            filter_problem: None,
            order_problem: None,
            order_input,
            order_provider: None,
            shown_order: Vec::new(),
            order_error: None,
            quick: None,
            referencing_picker: false,
            came_from: None,
            detail: None,
            aggregates: cx.new(|_| AggregatePanel::new()),
            view: GridView::Grid,
            alt: None,
            pending_value_filters: None,
            applied_filter: String::new(),
            show_recent: false,
            recent_filters: Vec::new(),
            count_task: None,
            counting: false,
            key,
            focus: cx.focus_handle(),
            init_task: None,
            describe_task: None,
            edit_sub: None,
            enum_labels: Default::default(),
            auto_submit: false,
            find: None,
            #[cfg(test)]
            format_dialog: None,
            #[cfg(test)]
            paste_mapping: None,
            #[cfg(test)]
            value_editor: None,
            review_sub: None,
            notified_read_only: false,
            applying: false,
            apply_task: None,
            apply_action: None,
            open_action: None,
            last_apply: None,
            saved: None,
            saved_count: 0,
            saved_clear: None,
            last_edit_error: None,
            _subs: vec![sub, order_sub, keys_sub],
        };
        this.init(
            open.unwrap_or_else(|| open_action(&this.object)),
            window,
            cx,
        );
        this
    }

    /// Open the dedicated data session, read the column metadata and build the grid, as steps of
    /// `tag`.
    fn init(&mut self, tag: ActionTag, window: &mut Window, cx: &mut Context<Self>) {
        self.open_action = Some(tag.clone());
        let object = self.object.clone();
        let (profile, password) = self.conns.read(cx).connection_params(&object.database);
        let rt = cx.global::<AppState>().runtime.clone();
        self.init_task = Some(cx.spawn_in(window, async move |this, cx| {
            let session = match SessionHandle::connect_in(&rt, &profile, password, Some(&tag)).await
            {
                Ok(s) => s,
                Err(e) => {
                    let msg = crate::grid::error_text(&e);
                    this.update(cx, |t, cx| {
                        t.phase = Phase::Failed(msg.into());
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };
            let session_in = session.in_action(&tag);
            let cols = session_in
                .step(t!("step-read-columns"))
                .table_columns(&object.schema, &object.name)
                .await;
            // Enum labels for the value editor (ADR-041), read once per tab. User-defined types
            // have oids from 16384 up (PostgreSQL's FirstNormalObjectId; CockroachDB's are higher
            // still), so built-in types cost no query; SQLite reports no oids.
            let mut enum_labels = std::collections::BTreeMap::new();
            if let Ok(cols) = &cols {
                let oids: std::collections::BTreeSet<u32> = cols
                    .iter()
                    .map(|c| c.type_oid)
                    .filter(|o| *o >= 16384)
                    .collect();
                for oid in oids {
                    if let Ok(labels) = session_in
                        .step(t!("step-enum-labels"))
                        .enum_labels(oid)
                        .await
                        && !labels.is_empty()
                    {
                        enum_labels.insert(oid, labels);
                    }
                }
            }
            // The full description decides editability; the grid still works without it (read-only).
            let described = std::time::Instant::now();
            let desc = session_in
                .step(t!("step-check-editable"))
                .describe_table(&object.database, &object.schema, &object.name)
                .await
                .map_err(|e| crate::grid::error_text(&e).to_string());
            crate::perf::since("describe", described);
            let estimate = session_in
                .step(t!("step-estimate"))
                .estimate_rows(&object.schema, &object.name)
                .await
                .ok()
                .flatten();
            this.update_in(cx, |t, window, cx| match cols {
                Ok(cols) if cols.is_empty() => {
                    t.phase =
                        Phase::Failed("The table has no columns (or it no longer exists).".into());
                    cx.notify();
                }
                Ok(cols) => {
                    t.enum_labels = enum_labels;
                    t.finish_init(session, cols, estimate, desc, window, cx)
                }
                Err(e) => {
                    t.phase = Phase::Failed(crate::grid::error_text(&e).into());
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn finish_init(
        &mut self,
        session: SessionHandle,
        cols: Vec<saveslot_core::TableColumn>,
        estimate: Option<i64>,
        desc: Result<saveslot_core::TableDescription, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (rt, widths) = {
            let st = cx.global::<AppState>();
            self.recent_filters = FilterHistory::new(st.db.clone()).recent(&self.key);
            (
                st.runtime.clone(),
                st.settings
                    .state
                    .column_widths
                    .get(&self.key)
                    .cloned()
                    .unwrap_or_default(),
            )
        };
        self.conns.update(cx, |c, cx| {
            c.register_data_session(self.tab_id, session.clone(), cx)
        });
        self.session = Some(session.clone());
        let target = |clause| filter_editor::Target {
            clause,
            conns: self.conns.clone(),
            database: self.object.database.clone(),
            schema: self.object.schema.clone(),
            table: self.object.name.clone(),
            engine: session.info().engine,
        };
        let filter_provider = filter_editor::BarProvider::new(target(saveslot_lang::Clause::Where));
        let order_provider =
            filter_editor::BarProvider::new(target(saveslot_lang::Clause::OrderBy));
        filter_editor::install(&self.filter, &filter_provider, cx);
        filter_editor::install(&self.order_input, &order_provider, cx);
        self.filter_provider = Some(filter_provider);
        let dialect = saveslot_lang::sql_dialect(session.info().engine);
        if let Some(example) = saveslot_lang::filter_example(dialect, &cols) {
            self.filter_example = Some(example);
            self.show_filter_placeholder(window, cx);
        }
        self.order_provider = Some(order_provider);
        self.bar_changed(true, cx);
        self.bar_changed(false, cx);
        let read_only_profile = self.conns.read(cx).profile.read_only || session.info().read_only;
        let layout = ColumnLayouts::new(cx.global::<AppState>().db.clone()).get(&self.key);
        let mut delegate = PagedTableDelegate::new(
            self.object.clone(),
            cols,
            estimate,
            session,
            rt,
            widths,
            layout,
        );
        delegate.page_size = cx.global::<AppState>().settings.user.data.page_size;
        match desc {
            Ok(d) => {
                self.conns.update(cx, |c, cx| c.record_row_identity(&d, cx));
                delegate.set_description(std::sync::Arc::new(d), read_only_profile);
            }
            Err(e) => {
                tracing::warn!(table = %self.object.name, error = %e, "could not describe the table");
                delegate.set_description_error(e, read_only_profile);
            }
        }
        if let Some(filters) = self.pending_value_filters.take() {
            delegate.value_filters = filters;
        }
        delegate.set_virtual_columns(self.virtual_columns(cx));
        delegate.set_virtual_keys(self.conns.read(cx).virtual_schema.foreign_keys.clone());
        if let Some(tag) = self.open_action.take() {
            delegate.begin_action(tag);
        }
        let state = cx.new(|cx| TableState::new(delegate, window, cx).cell_selectable(true));
        self._subs
            .push(cx.subscribe_in(&state, window, Self::on_table_event));
        // Header clicks sort inside the grid: show the new order in the `ORDER BY` bar.
        self._subs
            .push(cx.observe_in(&state, window, |this, table, window, cx| {
                this.follow_selection(window, cx);
                this.update_aggregates(cx);
                // A new row is submitted once the selection leaves it.
                this.submit_next(window, cx);
                // Columns held back by pending changes come once those are gone.
                this.follow_virtual_columns(cx);
                let order = table.read(cx).delegate().order.clone();
                if order != this.shown_order {
                    let text = saveslot_core::format_order(&order);
                    this.shown_order = order;
                    this.order_error = None;
                    this.order_input
                        .update(cx, |s, cx| s.set_value(text, window, cx));
                }
            }));
        self._subs.push(cx.observe(&state, |_, _, cx| cx.notify()));
        // Virtual columns and keys are declared elsewhere, and can change while the table is open.
        let conns = self.conns.clone();
        self._subs.push(cx.observe(&conns, |this, _, cx| {
            this.follow_virtual_columns(cx);
            this.follow_virtual_keys(cx);
            // The model of the table's database may have just arrived or changed.
            this.bar_changed(true, cx);
            this.bar_changed(false, cx);
        }));
        state.update(cx, |t, cx| t.delegate_mut().ensure_pages(cx));
        self.phase = Phase::Ready(state);
        cx.notify();
    }

    /// Describe the table again after it failed; editing becomes possible if it now succeeds.
    pub(crate) fn retry_describe(&mut self, cx: &mut Context<Self>) {
        let (Some(session), Some(table)) = (self.session.clone(), self.table().cloned()) else {
            return;
        };
        let object = self.object.clone();
        let read_only_profile = self.conns.read(cx).profile.read_only || session.info().read_only;
        let session = session.in_action(&ActionTag::new(t!(
            "action-describe",
            target = format!("{}.{}", object.schema, object.name)
        )));
        self.describe_task = Some(cx.spawn(async move |this, cx| {
            let res = session
                .describe_table(&object.database, &object.schema, &object.name)
                .await;
            this.update(cx, |this, cx| {
                this.describe_task = None;
                match res {
                    Ok(d) => {
                        this.conns
                            .update(cx, |c, cx| c.record_row_identity(&d, cx));
                        table.update(cx, |t, cx| {
                            t.delegate_mut()
                                .set_description(std::sync::Arc::new(d), read_only_profile);
                            cx.notify();
                        });
                    }
                    Err(e) => {
                        let msg = crate::grid::error_text(&e).to_string();
                        tracing::warn!(table = %object.name, error = %msg, "could not describe the table");
                        table.update(cx, |t, cx| {
                            t.delegate_mut().set_description_error(msg, read_only_profile);
                            cx.notify();
                        });
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Empty the filter bar and, when a typed filter was applied, show the rows without it, after
    /// the pending-changes guard. The sort and the value filters stay.
    fn clear_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.applied_filter.is_empty() {
            self.empty_filter_bar(window, cx);
            self.bar_changed(true, cx);
            return;
        }
        self.guard_pending(
            window,
            cx,
            std::rc::Rc::new(|t, window, cx| {
                t.empty_filter_bar(window, cx);
                t.set_filter(String::new(), cx);
            }),
        );
    }

    fn empty_filter_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
    }

    /// Export the table with the grid's current columns, filter and sort (not the page window).
    pub fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(table) = self.table().cloned() else {
            return;
        };
        let (columns, order, filter, value_filters, count, engine) = {
            let d = table.read(cx).delegate();
            (
                d.export_columns(),
                d.order.clone(),
                d.filter.clone(),
                d.value_filters.clone(),
                d.exact_count,
                d.engine(),
            )
        };
        let query = match saveslot_core::build_export_query(
            saveslot_core::dialect_for(engine),
            &self.object,
            &columns,
            &order,
            &filter,
            &value_filters,
        ) {
            Ok(q) => q,
            Err(e) => {
                notify(
                    window,
                    cx,
                    Notice::new(Severity::Error, "Cannot export", e.to_string()),
                );
                return;
            }
        };
        let name = format!("{}.{}", self.object.schema, self.object.name);
        let mut scope = format!("Table {name}");
        if let Some(f) = filter.as_deref().filter(|f| !f.trim().is_empty()) {
            scope.push_str(&format!(", filter: {f}"));
        }
        for v in &value_filters {
            scope.push_str(&format!(", {}", v.label()));
        }
        if !order.is_empty() {
            scope.push_str(", sorted as shown");
        }
        if let Some(n) = count {
            scope.push_str(&format!(", {} rows", saveslot_core::group_digits(n)));
        }
        let req = crate::export_dialog::request_for(
            &self.conns,
            &self.object.database,
            name,
            scope,
            query.sql,
            cx,
        )
        .with_params(query.params)
        .with_relation(self.object.clone());
        crate::export_dialog::open_export_dialog(req, window, cx);
    }

    fn table(&self) -> Option<&Entity<TableState<PagedTableDelegate>>> {
        match &self.phase {
            Phase::Ready(t) => Some(t),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn is_ready(&self) -> bool {
        self.table().is_some()
    }

    #[cfg(test)]
    pub fn is_failed(&self) -> bool {
        self.failure_for_test().is_some()
    }

    #[cfg(test)]
    pub(crate) fn failure_for_test(&self) -> Option<SharedString> {
        match &self.phase {
            Phase::Failed(why) => Some(why.clone()),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn table_for_test(&self) -> Option<Entity<TableState<PagedTableDelegate>>> {
        self.table().cloned()
    }

    #[cfg(test)]
    pub fn focus_filter_for_test(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter.update(cx, |s, cx| s.focus(window, cx));
    }

    #[cfg(test)]
    pub fn focus_order_for_test(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.order_input.update(cx, |s, cx| s.focus(window, cx));
    }

    #[cfg(test)]
    pub fn order_text_for_test(&self, cx: &gpui_kit::App) -> String {
        self.order_input.read(cx).value().to_string()
    }

    #[cfg(test)]
    pub fn count_exact_for_test(&mut self, cx: &mut Context<Self>) {
        self.count_exact(cx);
    }

    #[cfg(test)]
    pub fn toggle_hidden_for_test(&mut self, cx: &mut Context<Self>) {
        self.toggle_hidden(cx);
    }

    fn on_table_event(
        &mut self,
        _: &Entity<TableState<PagedTableDelegate>>,
        ev: &TableEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(table) = self.table().cloned() else {
            return;
        };
        match ev {
            TableEvent::SelectCell(r, c) => {
                // Keyboard navigation (no shift) restarts the range.
                table.update(cx, |t, cx| {
                    let d = t.delegate_mut();
                    if d.anchor.is_none() || d.focus != Some((*r, *c)) {
                        d.select_cell(*r, *c, false);
                    }
                    cx.notify();
                });
            }
            TableEvent::DoubleClickedCell(..) => self.edit_cell(window, cx),
            TableEvent::ColumnWidthsChanged(widths) => {
                let map = table.update(cx, |t, _| {
                    t.delegate_mut().remember_widths(widths);
                    t.delegate().column_widths()
                });
                cx.global_mut::<AppState>()
                    .settings
                    .state
                    .column_widths
                    .insert(self.key.clone(), map);
            }
            TableEvent::MoveColumn(..) => self.save_layout(window, cx),
            _ => {}
        }
    }

    // ---- filter ------------------------------------------------------------------------------

    /// The user edited a bar. A bar is one line, but the editor engine is a multi-line one that
    /// types the Enter key's own line break after the bar has applied itself, and a paste can
    /// bring several lines: take the breaks out, keeping the caret where it was, then analyse.
    fn bar_edited(&mut self, filter: bool, window: &mut Window, cx: &mut Context<Self>) {
        let state = if filter {
            &self.filter
        } else {
            &self.order_input
        };
        let (text, caret) = {
            let s = state.read(cx);
            (s.value().to_string(), s.cursor())
        };
        if text.contains(['\n', '\r']) {
            // A break at the very end is the Enter key's; one inside joins two lines of a paste.
            let one_line = |s: &str, whole: bool| {
                let s = if whole {
                    s.trim_end_matches(['\n', '\r'])
                } else {
                    s
                };
                s.replace("\r\n", " ").replace(['\n', '\r'], " ")
            };
            let caret = caret.min(text.len());
            let kept = one_line(&text[..caret], caret == text.len())
                .chars()
                .count();
            let flat = one_line(&text, true);
            state.update(cx, |s, cx| {
                s.set_value(flat, window, cx);
                s.set_cursor_position(
                    gpui_kit::component::input::Position::new(0, kept as u32),
                    window,
                    cx,
                );
            });
        }
        // Also after the edit above: setting the text does not report a change.
        self.bar_changed(filter, cx);
    }

    /// A bar's text changed (or its table's model did): underline what is wrong in it and keep
    /// the first message for the line under the bars.
    fn show_filter_placeholder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = filter_placeholder(self.filter_example.as_deref(), cx);
        self.filter
            .update(cx, |s, cx| s.set_placeholder(text, window, cx));
    }

    fn bar_changed(&mut self, filter: bool, cx: &mut Context<Self>) {
        let (state, provider) = if filter {
            (&self.filter, &self.filter_provider)
        } else {
            (&self.order_input, &self.order_provider)
        };
        let Some(provider) = provider.clone() else {
            return;
        };
        let (text, caret) = {
            let s = state.read(cx);
            (s.value().to_string(), s.cursor())
        };
        // A word that ends at the caret is still being typed, unless the filter was applied as is.
        let applied = filter && !text.trim().is_empty() && text.trim() == self.applied_filter;
        let typing_at = (!applied).then_some(caret);
        let problems = provider.problems(&text, typing_at, cx);
        let first = problems.first().map(|p| (text.clone(), p.message.clone()));
        filter_editor::show_problems(&state.clone(), &problems, cx);
        if filter {
            self.filter_problem = first;
        } else {
            self.order_problem = first;
        }
        cx.notify();
    }

    pub fn apply_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.filter.read(cx).value().to_string();
        self.guard_pending(
            window,
            cx,
            std::rc::Rc::new(move |t, _, cx| t.set_filter(text.clone(), cx)),
        );
    }

    /// Sort by the `ORDER BY` bar's text: plain columns with ASC/DESC (keyset paging seeks on
    /// them, ADR-035). Text that does not parse is reported under the bar and nothing reloads.
    pub fn apply_order(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(table) = self.table().cloned() else {
            return;
        };
        let text = self.order_input.read(cx).value().to_string();
        let parsed = {
            let d = table.read(cx).delegate();
            saveslot_core::parse_order(&text, d.stored_column_names())
        };
        let order = match parsed {
            Ok(order) => order,
            Err(e) => {
                self.order_error = Some(e.to_string());
                cx.notify();
                return;
            }
        };
        self.order_error = None;
        self.guard_pending(
            window,
            cx,
            std::rc::Rc::new(move |t, _, cx| {
                let Some(table) = t.table().cloned() else {
                    return;
                };
                let order = order.clone();
                table.update(cx, |t, cx| {
                    let filter = t.delegate().filter.clone();
                    t.delegate_mut().reload(filter, order, cx);
                });
            }),
        );
    }

    pub fn set_filter(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(table) = self.table().cloned() else {
            return;
        };
        let text = text.trim().to_owned();
        self.applied_filter = text.clone();
        let filter = (!text.is_empty()).then(|| text.clone());
        if let Some(f) = &filter {
            let history = FilterHistory::new(cx.global::<AppState>().db.clone());
            if let Err(e) = history.remember(&self.key, f) {
                tracing::warn!(error = %e, "could not remember the filter");
            }
            self.recent_filters = history.recent(&self.key);
        }
        self.show_recent = false;
        table.update(cx, |t, cx| {
            let order = t.delegate().order.clone();
            t.delegate_mut().reload(filter, order, cx);
        });
        self.bar_changed(true, cx);
        cx.notify();
    }

    /// Add a filter-by-value condition from the selected cells (ADR-037), after the pending-changes
    /// guard like any filter change.
    fn filter_by_value(&mut self, op: ValueOp, window: &mut Window, cx: &mut Context<Self>) {
        let Some(table) = self.table().cloned() else {
            return;
        };
        let Some(f) = table.read(cx).delegate().value_filter_from_selection(op) else {
            return;
        };
        self.update_value_filters(window, cx, move |v| {
            if !v.contains(&f) {
                v.push(f.clone());
            }
        });
    }

    #[cfg(test)]
    pub fn filter_by_value_for_test(
        &mut self,
        op: ValueOp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.filter_by_value(op, window, cx);
    }

    #[cfg(test)]
    pub fn clear_value_filters_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.update_value_filters(window, cx, |v| v.clear());
    }

    /// The virtual columns declared for this table, as `(name, expression)`.
    fn virtual_columns(&self, cx: &gpui_kit::App) -> Vec<(String, String)> {
        let o = &self.object;
        self.conns
            .read(cx)
            .virtual_schema
            .columns_of(&o.database, &o.schema, &o.name)
            .into_iter()
            .map(|c| (c.name.clone(), c.expression.clone()))
            .collect()
    }

    /// Reload with the columns as now declared. Pending changes come first: until they are
    /// applied or discarded the grid stays as it is.
    fn follow_virtual_columns(&mut self, cx: &mut Context<Self>) {
        let Some(table) = self.table().cloned() else {
            return;
        };
        let declared = self.virtual_columns(cx);
        table.update(cx, |t, cx| {
            let d = t.delegate_mut();
            if d.pending_count() > 0 || d.editing_cell().is_some() {
                return;
            }
            if d.set_virtual_columns(declared) {
                d.refresh(cx);
                t.refresh(cx);
            }
        });
    }

    /// Show the links of the virtual keys as now declared. Unlike virtual columns this reloads
    /// nothing, so pending changes do not hold it back.
    fn follow_virtual_keys(&mut self, cx: &mut Context<Self>) {
        let Some(table) = self.table().cloned() else {
            return;
        };
        let keys = self.conns.read(cx).virtual_schema.foreign_keys.clone();
        table.update(cx, |t, cx| {
            if t.delegate_mut().set_virtual_keys(keys) {
                cx.notify();
            }
        });
    }

    /// Open the quick filter bar for the selected cell's column. Its conditions join the value
    /// filters, so they run on the server as bound parameters (ADR-037).
    fn open_quick_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(table) = self.table().cloned() else {
            return;
        };
        let column = {
            let d = table.read(cx).delegate();
            d.focus
                .or(d.anchor)
                .filter(|(_, c)| !d.is_virtual_col(*c))
                .and_then(|(_, c)| d.column_meta(c))
                .map(|m| (m.name.clone(), m.type_name.clone()))
        };
        let Some((name, type_name)) = column else {
            return;
        };
        let bar = cx.new(|cx| QuickFilterBar::new(name, type_name, window, cx));
        let sub = cx.subscribe_in(
            &bar,
            window,
            |this, _, ev: &QuickFilterEvent, window, cx| {
                if let QuickFilterEvent::Apply(filters) = ev {
                    let filters = filters.clone();
                    this.update_value_filters(window, cx, move |v| {
                        for f in &filters {
                            if !v.contains(f) {
                                v.push(f.clone());
                            }
                        }
                    });
                }
                this.quick = None;
                cx.notify();
            },
        );
        self.quick = Some((bar, sub));
        cx.notify();
    }

    #[cfg(test)]
    pub fn quick_filter_for_test(
        &mut self,
        op: crate::grid::QuickOp,
        value: &str,
        to: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_quick_filter(window, cx);
        if let Some(bar) = self.quick.as_ref().map(|(b, _)| b.clone()) {
            bar.update(cx, |b, cx| b.fill_for_test(op, value, to, window, cx));
        }
    }

    fn update_value_filters(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl Fn(&mut Vec<ValueFilter>) + 'static,
    ) {
        self.guard_pending(
            window,
            cx,
            std::rc::Rc::new(move |t, _, cx| {
                if let Some(tb) = t.table().cloned() {
                    tb.update(cx, |tb, tcx| {
                        let d = tb.delegate_mut();
                        let mut v = d.value_filters.clone();
                        change(&mut v);
                        d.set_value_filters(v, tcx);
                    });
                }
            }),
        );
    }

    fn revert_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let t = self.applied_filter.clone();
        self.filter.update(cx, |s, cx| s.set_value(t, window, cx));
    }

    /// The labels the filter bar's list offers, and the message of the problem it shows.
    #[cfg(test)]
    pub fn filter_suggestions_for_test(&self, cx: &gpui_kit::App) -> (Vec<String>, Option<String>) {
        let Some(provider) = &self.filter_provider else {
            return (Vec::new(), None);
        };
        let (text, caret) = {
            let s = self.filter.read(cx);
            (s.value().to_string(), s.cursor())
        };
        let labels = provider
            .completions(&text, caret.min(text.len()), cx)
            .into_iter()
            .map(|c| c.label)
            .collect();
        let problem = self
            .filter_problem
            .as_ref()
            .filter(|(t, _)| *t == text)
            .map(|(_, m)| m.clone());
        (labels, problem)
    }

    /// The `ORDER BY` bar's text and the reason it was last refused.
    #[cfg(test)]
    pub fn order_bar_for_test(&self, cx: &gpui_kit::App) -> (String, Option<String>) {
        (
            self.order_input.read(cx).value().to_string(),
            self.order_error.clone(),
        )
    }

    #[cfg(test)]
    pub fn apply_order_text_for_test(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = text.to_owned();
        self.order_input
            .update(cx, |s, cx| s.set_value(text, window, cx));
        self.apply_order(window, cx);
    }

    /// How many underlines the filter bar shows.
    #[cfg(test)]
    pub fn filter_squiggles_for_test(&self, cx: &mut gpui_kit::App) -> usize {
        self.filter
            .update(cx, |e, _| e.diagnostics_mut().map_or(0, |d| d.len()))
    }

    #[cfg(test)]
    pub fn filter_text_for_test(&self, cx: &gpui_kit::App) -> String {
        self.filter.read(cx).value().to_string()
    }

    #[cfg(test)]
    pub fn clear_filter_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_filter(window, cx);
    }

    #[cfg(test)]
    pub fn filter_placeholder_for_test(&self, cx: &gpui_kit::App) -> String {
        self.filter
            .read(cx)
            .presentation()
            .placeholder()
            .to_string()
    }

    #[cfg(test)]
    pub fn recent_filters_for_test(&self) -> &[String] {
        &self.recent_filters
    }

    // ---- counting ------------------------------------------------------------------------------

    /// The status line's left part: total, loaded, fetching, viewing and the last fetch time,
    /// each a labelled value so the numbers read at a glance.
    fn status_segments(&self, status: &StatusInfo, cx: &mut Context<Self>) -> gpui_kit::Div {
        let theme = cx.theme();
        let (muted, fg, border, primary) = (
            theme.muted_foreground,
            theme.foreground,
            theme.border,
            theme.primary,
        );
        let sep = || div().w(px(1.)).h(px(14.)).bg(border);
        let value = |v: String| {
            div()
                .text_color(fg)
                .font_weight(gpui_kit::FontWeight::MEDIUM)
                .child(v)
        };
        let digits = |n: usize| saveslot_core::group_digits(n as i64);

        // Total, with the exact count next to it.
        let total = match status.total {
            TotalRows::Exact(n) => value(digits(n)).into_any_element(),
            TotalRows::Estimate(n) => div()
                .id("total-estimate")
                .child(value(format!("≈ {}", digits(n))))
                .tooltip(|window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(t!("data-total-estimate-tip"))
                        .build(window, cx)
                })
                .into_any_element(),
            TotalRows::Unknown => div()
                .id("total-unknown")
                .child(t!("data-total-unknown"))
                .tooltip(|window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(t!("data-total-unknown-tip"))
                        .build(window, cx)
                })
                .into_any_element(),
        };
        let mut total_part = h_flex()
            .gap(ui::space::XS)
            .items_center()
            .child(t!("data-total"))
            .child(total);
        if self.counting {
            total_part = total_part
                .child(Spinner::new().xsmall())
                .child(t!("data-counting"));
        } else if !matches!(status.total, TotalRows::Exact(_)) {
            total_part = total_part.child(
                ui::icon_button("count", IconName::Sigma, t!("data-count-exact"))
                    .xsmall()
                    .on_click(cx.listener(|this, _, _, cx| this.count_exact(cx))),
            );
        }

        // Loaded: rows held now, out of the total, with a small bar when the total is known.
        let known_total = match status.total {
            TotalRows::Exact(n) | TotalRows::Estimate(n) => Some(n),
            TotalRows::Unknown => None,
        };
        let mut loaded_part = h_flex()
            .id("loaded")
            .gap(ui::space::XS)
            .items_center()
            .child(t!("data-loaded"))
            .child(value(digits(status.loaded)));
        if let Some(n) = known_total.filter(|n| *n > 0) {
            let share = (status.loaded as f32 / n as f32).clamp(0., 1.);
            loaded_part = loaded_part
                .child(t!("data-of-total", total = digits(n)))
                .child(
                    div().w(px(48.)).h(px(4.)).rounded_full().bg(border).child(
                        div()
                            .h_full()
                            // A sliver stays visible when a big table has only a little loaded.
                            .w(px(if status.loaded > 0 {
                                (48. * share).max(2.)
                            } else {
                                0.
                            }))
                            .rounded_full()
                            .bg(primary),
                    ),
                );
        }
        let loaded_part = loaded_part.tooltip(|window, cx| {
            gpui_kit::component::tooltip::Tooltip::new(t!("data-loaded-tip")).build(window, cx)
        });

        let mut bar = h_flex()
            .flex_shrink_0()
            .gap(ui::space::MD)
            .px(ui::space::MD)
            .h(ui::FOOTER_HEIGHT)
            .items_center()
            .border_t_1()
            .border_color(border)
            .bg(cx.theme().tab_bar)
            .text_size(ui::text::SM)
            .text_color(muted)
            .child(total_part)
            .child(sep())
            .child(loaded_part);

        if status.fetching > 0 || self.counting {
            bar = bar.child(sep());
            let mut fetching = h_flex().gap(ui::space::XS).items_center();
            if status.fetching > 0 {
                fetching = fetching
                    .child(Spinner::new().xsmall())
                    .child(t!("data-fetching"))
                    .child(value(t!(
                        "data-fetching-rows",
                        count = status.fetching as i64,
                        rows = digits(status.fetching)
                    )));
            }
            bar = bar.child(
                fetching.child(
                    Button::new("cancel-load")
                        .xsmall()
                        .map(|b| ui::label_font(b, cx))
                        .label(t!("data-cancel-load"))
                        .with_variant(crate::ui::destructive(cx))
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_load(cx))),
                ),
            );
        }

        if let Some(range) = status.showing.clone().map(format_range) {
            let viewing = h_flex()
                .gap(ui::space::XS)
                .items_center()
                .child(t!("data-viewing"))
                .child(value(if status.approximate_position {
                    format!("≈ {range}")
                } else {
                    range
                }));
            bar = bar.child(sep()).child(if status.approximate_position {
                viewing
                    .id("showing-approx")
                    .tooltip(|window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(t!("data-showing-approx-tip"))
                            .build(window, cx)
                    })
                    .into_any_element()
            } else {
                viewing.into_any_element()
            });
        }
        if let Some(e) = status.elapsed {
            bar = bar.child(sep()).child(
                h_flex()
                    .id("last-fetch")
                    .gap(ui::space::XS)
                    .items_center()
                    .child(Icon::new(IconName::Clock).size_3())
                    .child(fmt_elapsed(e))
                    .tooltip(|window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(t!("data-last-fetch-tip"))
                            .build(window, cx)
                    }),
            );
        }
        bar
    }

    fn count_exact(&mut self, cx: &mut Context<Self>) {
        let (Some(session), Some(table)) = (self.session.clone(), self.table().cloned()) else {
            return;
        };
        if self.counting {
            return;
        }
        let filter = (!self.applied_filter.is_empty()).then(|| self.applied_filter.clone());
        let value_filters = table.read(cx).delegate().value_filters.clone();
        let object = self.object.clone();
        self.counting = true;
        let session = session.in_action(&ActionTag::new(t!(
            "action-count",
            target = format!("{}.{}", object.schema, object.name)
        )));
        self.count_task = Some(cx.spawn(async move |this, cx| {
            let res = session.count_exact(&object, &filter, &value_filters).await;
            this.update(cx, |t, cx| {
                t.counting = false;
                t.count_task = None;
                if let Ok(n) = res {
                    table.update(cx, |tb, cx| {
                        tb.delegate_mut().set_exact_count(Some(n));
                        cx.notify();
                    });
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Cancel a running count or page load, server side too.
    pub fn cancel_load(&mut self, cx: &mut Context<Self>) {
        if self.counting {
            self.counting = false;
            self.count_task = None;
            if let Some(s) = self.session.clone() {
                let rt = &cx.global::<AppState>().runtime;
                s.cancel_in_background(rt, std::time::Duration::from_secs(15));
            }
        }
        if let Some(t) = self.table().cloned() {
            t.update(cx, |t, cx| t.delegate_mut().cancel(cx));
        }
        cx.notify();
    }

    // ---- selection / copy / inspect -------------------------------------------------------------

    pub fn selection(&self, cx: &gpui_kit::App) -> Option<CellRange> {
        let t = self.table()?.read(cx);
        t.delegate()
            .range()
            .or_else(|| t.selected_cell().map(CellRange::single))
    }

    /// Hand the selected range's cells to the aggregate panel. A single cell shows none.
    fn update_aggregates(&mut self, cx: &mut Context<Self>) {
        let Some(table) = self.table().cloned() else {
            return;
        };
        let (engine, input) = {
            let d = table.read(cx).delegate();
            let input = match d.range().filter(|r| r.cell_count() > 1) {
                None => PanelInput::None,
                Some(range) => match d.values(range) {
                    Err(row) => PanelInput::Unloaded(row + 1),
                    Ok(rows) => {
                        let cats: Vec<_> =
                            range.col_range().map(|c| d.column_category(c)).collect();
                        PanelInput::Cells(
                            rows.into_iter()
                                .flat_map(|row| cats.iter().copied().zip(row))
                                .collect(),
                        )
                    }
                },
            };
            (d.engine(), input)
        };
        self.aggregates.update(cx, |p, cx| p.set(engine, input, cx));
    }

    /// Show `view` instead of the grid. Leaving the grid takes a snapshot of the selected rows
    /// (or those on screen); moving between the other views keeps it.
    pub fn show_view(&mut self, view: GridView, window: &mut Window, cx: &mut Context<Self>) {
        self.view = view;
        if view == GridView::Grid {
            self.alt = None;
        } else if let Some(alt) = &self.alt {
            alt.update(cx, |a, cx| a.set_view(view, window, cx));
        } else if let Some((rows, dialect)) = self.view_rows(cx) {
            self.alt = Some(cx.new(|cx| AltView::new(view, rows, dialect, window, cx)));
        }
        cx.notify();
    }

    fn view_rows(
        &self,
        cx: &gpui_kit::App,
    ) -> Option<(ViewRows, &'static dyn saveslot_core::Dialect)> {
        let d = self.table()?.read(cx).delegate();
        let rows = match d.range().filter(|r| r.row_range().count() > 1) {
            Some(r) => *r.row_range().start()..r.row_range().end() + 1,
            None => d.rows_on_screen(),
        };
        let headers = d.headers();
        let cols = headers.len();
        // Rows whose page is not loaded are left out.
        let loaded: Vec<(usize, Vec<Option<String>>)> = rows
            .filter_map(|r| {
                Some((
                    r,
                    (0..cols)
                        .map(|c| d.raw_value(r, c))
                        .collect::<Option<_>>()?,
                ))
            })
            .collect();
        let first_row = loaded.first().map_or(0, |(r, _)| *r);
        let focus = d.focus.or(d.anchor).map_or(0, |(r, _)| r);
        let current = loaded.iter().position(|(r, _)| *r == focus).unwrap_or(0);
        let comment = |name: &str| {
            d.description()?
                .columns
                .iter()
                .find(|c| c.name == name)?
                .comment
                .clone()
        };
        let rows = ViewRows {
            types: (0..cols)
                .map(|c| {
                    d.column_meta(c)
                        .map(|m| m.type_name.clone())
                        .unwrap_or_default()
                })
                .collect(),
            comments: headers.iter().map(|h| comment(h)).collect(),
            categories: (0..cols).map(|c| d.column_category(c)).collect(),
            right_aligned: (0..cols)
                .map(|c| d.column_class(c).right_aligned())
                .collect(),
            headers,
            rows: loaded.into_iter().map(|(_, r)| r).collect(),
            first_row,
            current,
        };
        Some((rows, saveslot_core::dialect_for(d.engine())))
    }

    #[cfg(test)]
    pub fn alt_view_for_test(&self) -> Option<Entity<AltView>> {
        self.alt.clone()
    }

    #[cfg(test)]
    pub fn aggregates_for_test(&self) -> Entity<AggregatePanel> {
        self.aggregates.clone()
    }

    fn extend(&mut self, delta: (isize, isize), cx: &mut Context<Self>) {
        let Some(table) = self.table().cloned() else {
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

    pub fn inspect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(table) = self.table().cloned() else {
            return;
        };
        let target = {
            let t = table.read(cx);
            t.delegate().focus.or_else(|| t.selected_cell())
        };
        let Some((r, c)) = target else { return };
        let (name, type_name, class, value) = {
            let d = table.read(cx).delegate();
            let Some(meta) = d.column_meta(c) else { return };
            (
                meta.name.clone(),
                meta.type_name.clone(),
                d.column_class(c),
                d.raw_value(r, c),
            )
        };
        let Some(value) = value else {
            notify(
                window,
                cx,
                Notice::new(Severity::Info, "Inspect", "That row is not loaded yet."),
            );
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

    fn toggle_hidden(&mut self, cx: &mut Context<Self>) {
        let Some(table) = self.table().cloned() else {
            return;
        };
        table.update(cx, |t, cx| {
            let show = !t.delegate().show_hidden;
            t.delegate_mut().set_show_hidden(show, cx);
            t.refresh(cx);
        });
    }
}

impl Focusable for DataTab {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DataTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let border = cx.theme().border;
        let root = v_flex()
            .id(("data-tab", self.tab_id))
            .key_context(CTX_DATA_GRID)
            .track_focus(&self.focus)
            .size_full()
            .on_action(cx.listener(|this, _: &CopySelection, w, cx| this.copy(CopyAs::Tsv, w, cx)))
            .on_action(cx.listener(|this, _: &CopyWithHeaders, w, cx| {
                this.copy(CopyAs::TsvWithHeaders, w, cx)
            }))
            .on_action(cx.listener(|this, _: &CopyAsCsv, w, cx| this.copy(CopyAs::Csv, w, cx)))
            .on_action(cx.listener(|this, _: &CopyAsJson, w, cx| this.copy(CopyAs::Json, w, cx)))
            .on_action(
                cx.listener(|this, _: &CopyAsSqlIn, w, cx| this.copy(CopyAs::SqlInList, w, cx)),
            )
            .on_action(
                cx.listener(|this, _: &CopyAsMarkdown, w, cx| this.copy(CopyAs::Markdown, w, cx)),
            )
            .on_action(
                cx.listener(|this, _: &CopyAsSqlInsert, w, cx| this.copy(CopyAs::SqlInsert, w, cx)),
            )
            .on_action(
                cx.listener(|this, _: &CopyAsSqlUpdate, w, cx| this.copy(CopyAs::SqlUpdate, w, cx)),
            )
            .on_action(
                cx.listener(|this, _: &CopyAsSqlWhere, w, cx| this.copy(CopyAs::SqlWhere, w, cx)),
            )
            .on_action(
                cx.listener(|this, _: &CopyAsJsonLines, w, cx| this.copy(CopyAs::JsonLines, w, cx)),
            )
            .on_action(cx.listener(|this, _: &CopyAsXml, w, cx| this.copy(CopyAs::Xml, w, cx)))
            .on_action(cx.listener(|this, _: &CopyAsHtml, w, cx| this.copy(CopyAs::Html, w, cx)))
            .on_action(
                cx.listener(|this, _: &CopyAsSqlUpsert, w, cx| this.copy(CopyAs::SqlUpsert, w, cx)),
            )
            .on_action(cx.listener(|this, a: &CopyAsTemplate, w, cx| {
                this.copy_with_template(&a.name, w, cx)
            }))
            .on_action(cx.listener(|this, _: &ChooseColumns, w, cx| this.choose_columns(w, cx)))
            .on_action(cx.listener(|this, _: &FormatColumn, w, cx| this.format_column(w, cx)))
            .on_action(cx.listener(|this, _: &FreezeColumns, w, cx| this.freeze_columns(w, cx)))
            .on_action(cx.listener(|this, _: &UnfreezeColumns, w, cx| this.unfreeze_columns(w, cx)))
            .on_action(cx.listener(|this, _: &HideColumn, w, cx| this.hide_column(w, cx)))
            .on_action(cx.listener(|this, _: &FindInGrid, w, cx| this.open_find(w, cx)))
            .on_action(cx.listener(|this, _: &FindNext, w, cx| this.find_step(true, w, cx)))
            .on_action(cx.listener(|this, _: &FindPrevious, w, cx| this.find_step(false, w, cx)))
            .on_action(cx.listener(|this, _: &InspectCell, w, cx| this.inspect(w, cx)))
            .on_action(
                cx.listener(|this, _: &FilterEqual, w, cx| {
                    this.filter_by_value(ValueOp::Eq, w, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &FilterNotEqual, w, cx| {
                this.filter_by_value(ValueOp::NotEq, w, cx)
            }))
            .on_action(
                cx.listener(|this, _: &FilterLess, w, cx| this.filter_by_value(ValueOp::Lt, w, cx)),
            )
            .on_action(cx.listener(|this, _: &FilterGreater, w, cx| {
                this.filter_by_value(ValueOp::Gt, w, cx)
            }))
            .on_action(cx.listener(|this, _: &FilterStartsWith, w, cx| {
                this.filter_by_value(ValueOp::StartsWith, w, cx)
            }))
            .on_action(cx.listener(|this, _: &FilterIsNull, w, cx| {
                this.filter_by_value(ValueOp::IsNull, w, cx)
            }))
            .on_action(cx.listener(|this, _: &FilterIsNotNull, w, cx| {
                this.filter_by_value(ValueOp::IsNotNull, w, cx)
            }))
            .on_action(cx.listener(|this, _: &FilterInSelection, w, cx| {
                this.filter_by_value(ValueOp::In, w, cx)
            }))
            .on_action(cx.listener(|this, _: &ClearValueFilters, w, cx| {
                this.update_value_filters(w, cx, |v| v.clear())
            }))
            .on_action(cx.listener(|this, _: &FilterColumn, w, cx| this.open_quick_filter(w, cx)))
            .on_action(
                cx.listener(|this, _: &GoToReferencedRow, w, cx| this.go_to_referenced_row(w, cx)),
            )
            .on_action(cx.listener(|this, _: &ShowReferencingRows, w, cx| {
                this.open_referencing_picker(w, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleHiddenColumns, _, cx| this.toggle_hidden(cx)))
            .on_action(cx.listener(|this, _: &CountExact, _, cx| this.count_exact(cx)))
            .on_action(cx.listener(|this, _: &ExportData, w, cx| this.export(w, cx)))
            .on_action(cx.listener(|this, _: &CancelLoad, _, cx| this.cancel_load(cx)))
            .on_action(cx.listener(|this, _: &Refresh, window, cx| {
                this.guard_pending(
                    window,
                    cx,
                    std::rc::Rc::new(|t, _, cx| {
                        if let Some(tb) = t.table().cloned() {
                            tb.update(cx, |tb, tcx| tb.delegate_mut().refresh(tcx));
                        }
                    }),
                );
            }))
            .on_action(cx.listener(|this, _: &EditCell, w, cx| this.edit_cell(w, cx)))
            .on_action(cx.listener(|this, _: &SetNull, w, cx| this.set_null(w, cx)))
            .on_action(cx.listener(|this, _: &SetDefault, w, cx| this.set_default(w, cx)))
            .on_action(cx.listener(|this, _: &RevertCell, _, cx| this.revert_cell(cx)))
            .on_action(cx.listener(|this, _: &RevertRow, _, cx| this.revert_row(cx)))
            .on_action(cx.listener(|this, _: &DeleteRow, w, cx| this.delete_row(w, cx)))
            .on_action(cx.listener(|this, _: &InsertRow, w, cx| this.insert_row(w, cx)))
            .on_action(cx.listener(|this, _: &FillDown, w, cx| this.fill_down(w, cx)))
            .on_action(cx.listener(|this, _: &CloneRow, w, cx| this.clone_row(w, cx)))
            .on_action(cx.listener(|this, _: &PasteCells, w, cx| this.paste(w, cx)))
            .on_action(cx.listener(|this, _: &PasteAsNewRows, w, cx| this.paste_as_new_rows(w, cx)))
            .on_action(
                cx.listener(|this, _: &SetSelectionValue, w, cx| this.set_selection_value(w, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ToggleAutoSubmit, w, cx| this.toggle_auto_submit(w, cx)),
            )
            .on_action(cx.listener(|this, _: &ApplyChanges, w, cx| this.review(w, cx)))
            .on_action(cx.listener(|this, _: &ToggleBool, w, cx| this.toggle_bool(w, cx)))
            .on_action(cx.listener(|this, _: &CancelCellEdit, w, cx| this.cancel_cell_edit(w, cx)))
            .on_action(cx.listener(|this, _: &OpenCellEditor, w, cx| this.open_cell_editor(w, cx)))
            .on_action(
                cx.listener(|this, _: &CommitCellEdit, w, cx| this.commit_cell_edit(None, w, cx)),
            )
            .on_action(
                cx.listener(|this, _: &CommitAndNext, w, cx| this.commit_cell_edit(Some(1), w, cx)),
            )
            .on_action(cx.listener(|this, _: &CommitAndPrevious, w, cx| {
                this.commit_cell_edit(Some(-1), w, cx)
            }))
            .on_action(cx.listener(|this, _: &DiscardChanges, w, cx| {
                this.guard_pending(w, cx, std::rc::Rc::new(|_, _, _| {}));
            }))
            .on_key_down(cx.listener(|this, ev: &gpui_kit::KeyDownEvent, w, cx| {
                let k = &ev.keystroke;
                // The text fields of this view are inside it, and their keys come by here too.
                let on_grid = this.focus.is_focused(w)
                    || this
                        .table()
                        .is_some_and(|t| t.read(cx).focus_handle(cx).is_focused(w));
                if k.modifiers.control || k.modifiers.alt || k.modifiers.platform || !on_grid {
                    return;
                }
                if let Some(ch) = k
                    .key_char
                    .as_deref()
                    .filter(|c| c.chars().count() == 1 && !c.chars().all(char::is_whitespace))
                {
                    this.type_to_edit(ch, w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ExtendUp, _, cx| this.extend((-1, 0), cx)))
            .on_action(cx.listener(|this, _: &ExtendDown, _, cx| this.extend((1, 0), cx)))
            .on_action(cx.listener(|this, _: &ExtendLeft, _, cx| this.extend((0, -1), cx)))
            .on_action(cx.listener(|this, _: &ExtendRight, _, cx| this.extend((0, 1), cx)));

        let table = match &self.phase {
            Phase::Loading => {
                return root.child(ui::loading(t!("loading-table"), cx));
            }
            Phase::Failed(msg) => {
                return root.child(ui::error_state(
                    t!("data-open-failed"),
                    msg.clone(),
                    Vec::new(),
                    cx,
                ));
            }
            Phase::Ready(t) => t.clone(),
        };

        let (status, error, has_hidden, show_hidden, editing) = {
            let d = table.read(cx).delegate();
            (
                d.status(),
                d.error.clone(),
                d.has_hidden_columns(),
                d.show_hidden,
                d.editing_cell().and_then(|(_, c)| {
                    let m = d.column_meta(c)?;
                    Some((m.name.clone(), m.type_name.clone()))
                }),
            )
        };
        let recent = if self.show_recent {
            self.recent_filters.clone()
        } else {
            Vec::new()
        };

        let warning = cx.theme().warning;
        let clearable = !self.applied_filter.is_empty() || !self.filter.read(cx).value().is_empty();
        // Row 1: what is shown (filter) and what can be done with it (refresh, export).
        let mut bar = v_flex()
            .flex_shrink_0()
            .border_b_1()
            .border_color(border)
            .child(
                ui::toolbar(cx)
                    .border_b_0()
                    .child(
                        div()
                            .key_context(CTX_DATA_FILTER)
                            .flex_1()
                            .min_w_0()
                            .on_action(cx.listener(|this, _: &RevertFilter, w, cx| {
                                this.revert_filter(w, cx)
                            }))
                            .child(
                                filter_editor::render_bar(
                                    &self.filter,
                                    IconName::Funnel,
                                    window,
                                    cx,
                                )
                                .children(clearable.then(|| {
                                    div()
                                        .flex_shrink_0()
                                        .debug_selector(|| "clear-filter".into())
                                        .child(
                                            ui::icon_button(
                                                "clear-filter",
                                                IconName::Close,
                                                t!("data-clear-filter"),
                                            )
                                            .xsmall()
                                            .on_click(
                                                cx.listener(|this, _, w, cx| {
                                                    this.clear_filter(w, cx)
                                                }),
                                            ),
                                        )
                                })),
                            ),
                    )
                    .child(
                        div()
                            .w(px(280.))
                            .flex_shrink_0()
                            .child(filter_editor::render_bar(
                                &self.order_input,
                                IconName::ArrowUpDown,
                                window,
                                cx,
                            )),
                    )
                    .child(
                        ui::icon_button(
                            "recent",
                            IconName::ClockArrowLeft,
                            t!("data-recent-filters"),
                        )
                        .selected(self.show_recent)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_recent = !this.show_recent;
                            cx.notify();
                        })),
                    )
                    .child(
                        Button::new("apply")
                            .small()
                            .outline()
                            .map(|b| ui::label_font(b, cx))
                            .label(t!("data-apply-filter"))
                            .on_click(cx.listener(|this, _, w, cx| this.apply_filter(w, cx))),
                    )
                    .child(ui::separator(cx))
                    .child(
                        ui::action_button(
                            "refresh",
                            IconName::RefreshCw,
                            t!("data-refresh"),
                            &Refresh,
                        )
                        .on_click(
                            cx.listener(|_, _, w, cx| w.dispatch_action(Box::new(Refresh), cx)),
                        ),
                    )
                    .child(
                        ui::icon_button("columns", IconName::Columns3, t!("columns-title"))
                            .on_click(cx.listener(|this, _, w, cx| this.choose_columns(w, cx))),
                    )
                    .child(
                        ui::action_button("find", IconName::Search, t!("find-title"), &FindInGrid)
                            .on_click(cx.listener(|this, _, w, cx| this.open_find(w, cx))),
                    )
                    .child(
                        ui::action_button(
                            "export",
                            IconName::Download,
                            t!("data-export"),
                            &ExportData,
                        )
                        .on_click(cx.listener(|this, _, w, cx| this.export(w, cx))),
                    ),
            );
        let value_filters = self
            .table()
            .map(|t| t.read(cx).delegate().value_filters.clone())
            .unwrap_or_default();
        if let Some(nav) = self.render_navigation(cx) {
            bar = bar.child(nav);
        }
        if let Some((quick, _)) = &self.quick {
            bar = bar.child(quick.clone());
        }
        if !value_filters.is_empty() {
            let mut chips = h_flex()
                .flex_wrap()
                .gap(ui::space::XS)
                .px(ui::space::SM)
                .pb(ui::space::SM)
                .child(
                    div()
                        .text_size(ui::text::SM)
                        .text_color(muted)
                        .child(t!("data-value-filters")),
                );
            for (i, f) in value_filters.iter().enumerate() {
                chips = chips.child(
                    Button::new(("value-filter", i))
                        .xsmall()
                        .outline()
                        .label(f.label())
                        .icon(Icon::new(IconName::Close).text_color(cx.theme().danger))
                        .tooltip(t!("data-remove-value-filter"))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.update_value_filters(w, cx, move |v| {
                                if i < v.len() {
                                    v.remove(i);
                                }
                            })
                        })),
                );
            }
            bar = bar.child(chips);
        }
        if !recent.is_empty() {
            let mut chips = h_flex()
                .flex_wrap()
                .gap(ui::space::XS)
                .px(ui::space::SM)
                .pb(ui::space::SM);
            for (i, f) in recent.iter().enumerate() {
                let f2 = f.clone();
                chips = chips.child(
                    Button::new(("recent-filter", i))
                        .xsmall()
                        .outline()
                        .label(f.clone())
                        .on_click(cx.listener(move |this, _, w, cx| {
                            let text = f2.clone();
                            this.filter
                                .update(cx, |s, cx| s.set_value(text.clone(), w, cx));
                            this.set_filter(text, cx);
                        })),
                );
            }
            bar = bar.child(chips);
        }
        let filter_text = self.filter.read(cx).value().to_string();
        let order_text = self.order_input.read(cx).value().to_string();
        let problem = [
            (&self.filter_problem, &filter_text),
            (&self.order_problem, &order_text),
        ]
        .into_iter()
        .find_map(|(p, text)| {
            p.as_ref()
                .filter(|(t, _)| t == text)
                .map(|(_, m)| m.clone())
        });
        if let Some(e) = &self.order_error {
            bar = bar.child(
                h_flex()
                    .gap(ui::space::XS)
                    .px(ui::space::MD)
                    .pb(ui::space::SM)
                    .text_size(ui::text::SM)
                    .text_color(danger)
                    .child(Icon::new(IconName::CircleX).size_3())
                    .child(e.clone()),
            );
        }
        if let Some(p) = problem {
            bar = bar.child(
                h_flex()
                    .gap(ui::space::XS)
                    .px(ui::space::MD)
                    .pb(ui::space::SM)
                    .text_size(ui::text::SM)
                    .text_color(muted)
                    .child(Icon::new(IconName::TriangleAlert).size_3())
                    .child(p),
            );
        }
        if let Some(e) = error {
            bar = bar.child(
                h_flex()
                    .gap(ui::space::XS)
                    .px(ui::space::MD)
                    .pb(ui::space::SM)
                    .text_size(ui::text::SM)
                    .text_color(danger)
                    .child(Icon::new(IconName::CircleX).size_3())
                    .child(e),
            );
        }
        if let Some(find) = self.render_find_bar(cx) {
            bar = bar.child(find);
        }
        // Row 2: editing, or the reason the grid is read-only.
        let (pending, reason, edit_error, describe_failed) = {
            let d = table.read(cx).delegate();
            (
                d.pending_count(),
                d.read_only_reason(),
                d.edit.errors.values().next().cloned(),
                d.description_failed(),
            )
        };
        let editable = reason.is_none();
        let mut edit_row = h_flex()
            .h(px(32.))
            .px(ui::space::SM)
            .gap(ui::space::XS)
            .border_t_1()
            .border_color(border);
        match reason {
            Some(why) => {
                let text = t!("data-read-only", reason = why);
                edit_row = edit_row.child(
                    h_flex()
                        .id("read-only-reason")
                        .flex_1()
                        .min_w_0()
                        .gap(ui::space::XS)
                        .px(ui::space::XS)
                        .text_size(ui::text::SM)
                        .text_color(if describe_failed { warning } else { muted })
                        .child(
                            Icon::new(if describe_failed {
                                IconName::TriangleAlert
                            } else {
                                IconName::Lock
                            })
                            .size_3()
                            .flex_shrink_0(),
                        )
                        // A server message can be long: one line here, all of it on hover.
                        .child(div().min_w_0().truncate().child(text.clone()))
                        .tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(text.clone())
                                .build(window, cx)
                        }),
                );
                if describe_failed {
                    edit_row = edit_row.child(
                        Button::new("retry-describe")
                            .small()
                            .ghost()
                            .icon(IconName::RefreshCw)
                            .label(t!("data-retry-describe"))
                            .loading(self.describe_task.is_some())
                            .disabled(self.describe_task.is_some())
                            .on_click(cx.listener(|this, _, _, cx| this.retry_describe(cx))),
                    );
                }
            }
            None => {
                edit_row = edit_row
                    .child(
                        ui::action_button(
                            "add-row",
                            IconName::Plus,
                            t!("data-add-row"),
                            &InsertRow,
                        )
                        .on_click(cx.listener(|this, _, w, cx| this.insert_row(w, cx))),
                    )
                    .child(
                        ui::action_button(
                            "del-row",
                            IconName::Trash,
                            t!("data-delete-row"),
                            &DeleteRow,
                        )
                        .with_variant(crate::ui::destructive(cx))
                        .on_click(cx.listener(|this, _, w, cx| this.delete_row(w, cx))),
                    )
                    .child(
                        Button::new("auto-submit")
                            .small()
                            .ghost()
                            .icon(IconName::Zap)
                            .map(|b| ui::label_font(b, cx))
                            .label(t!("auto-submit"))
                            .selected(self.auto_submit())
                            .tooltip(t!("auto-submit-tooltip"))
                            .on_click(cx.listener(|this, _, w, cx| this.toggle_auto_submit(w, cx))),
                    )
                    .child(ui::spacer());
                if self.applying {
                    edit_row = edit_row
                        .child(crate::anim::art("saving-art", crate::anim::Art::Saving, 1))
                        .child(ui::caption(t!("data-applying"), cx));
                } else if let Some(n) = self.saved {
                    edit_row = edit_row
                        .child(crate::anim::art(
                            ("saved-art", n),
                            crate::anim::Art::Saved,
                            1,
                        ))
                        .child(ui::caption(t!("data-applied"), cx));
                }
                if pending > 0 {
                    edit_row = edit_row
                        .child(ui::badge(t!("data-pending", count = pending), warning, cx))
                        .child(
                            Button::new("discard")
                                .small()
                                .map(|b| ui::label_font(b, cx))
                                .label(t!("data-discard"))
                                .tooltip_with_action(
                                    t!("data-discard"),
                                    &DiscardChanges,
                                    context_of(&DiscardChanges),
                                )
                                .with_variant(crate::ui::destructive(cx))
                                .on_click(cx.listener(|this, _, w, cx| {
                                    this.guard_pending(w, cx, std::rc::Rc::new(|_, _, _| {}));
                                })),
                        )
                        .child(
                            Button::new("review")
                                .small()
                                .primary()
                                .icon(IconName::Check)
                                .map(|b| ui::label_font(b, cx))
                                .label(t!("data-review-apply"))
                                .tooltip_with_action(
                                    t!("data-review-apply"),
                                    &ApplyChanges,
                                    context_of(&ApplyChanges),
                                )
                                .disabled(self.applying)
                                .on_click(cx.listener(|this, _, w, cx| this.review(w, cx))),
                        );
                }
            }
        }
        bar = bar.child(edit_row);
        if let Some(e) = edit_error {
            bar = bar.child(
                h_flex()
                    .gap(ui::space::XS)
                    .px(ui::space::MD)
                    .py(ui::space::XS)
                    .text_size(ui::text::SM)
                    .text_color(danger)
                    .child(Icon::new(IconName::CircleX).size_3())
                    .child(t!("data-apply-failed", message = e.to_string())),
            );
        }

        let status_bar = self.status_segments(&status, cx);
        let mut status_bar = status_bar;
        if self.auto_submit() {
            status_bar = status_bar.child(ui::badge(t!("auto-submit"), cx.theme().warning, cx));
        }
        status_bar = status_bar.child(ui::spacer());
        let this = cx.entity().downgrade();
        status_bar = status_bar.child(view_switcher(Some(self.view), move |v, w, cx| {
            let _ = this.update(cx, |t, cx| t.show_view(v, w, cx));
        }));
        // The editor's keys are not visible anywhere else while it is open.
        if let Some((column, ty)) = editing {
            status_bar = status_bar.child(div().truncate().child(editing_text(&column, &ty, cx)));
        }
        if has_hidden {
            status_bar = status_bar.child(
                ui::icon_button(
                    "hidden",
                    if show_hidden {
                        IconName::EyeOff
                    } else {
                        IconName::Eye
                    },
                    if show_hidden {
                        t!("data-hide-hidden")
                    } else {
                        t!("data-show-hidden")
                    },
                )
                .xsmall()
                .selected(show_hidden)
                .on_click(cx.listener(|this, _, _, cx| this.toggle_hidden(cx))),
            );
        }

        let empty = table.read(cx).delegate().known_empty();
        let mut body = div()
            .flex_1()
            .relative()
            .child(DataTable::new(&table).stripe(true));
        if empty {
            let filter = self.applied_filter.trim().to_owned();
            let state = if filter.is_empty() {
                let add: Vec<AnyElement> = editable
                    .then(|| {
                        Button::new("empty-add-row")
                            .primary()
                            .icon(IconName::Plus)
                            .map(|b| ui::label_font(b, cx))
                            .label(t!("data-add-row"))
                            .tooltip_with_action(
                                t!("data-add-row"),
                                &InsertRow,
                                context_of(&InsertRow),
                            )
                            .on_click(cx.listener(|this, _, w, cx| this.insert_row(w, cx)))
                            .into_any_element()
                    })
                    .into_iter()
                    .collect();
                ui::empty_state(
                    t!("data-empty-title"),
                    if editable {
                        t!("data-empty-body-editable")
                    } else {
                        t!("data-empty-body")
                    },
                    add,
                    cx,
                )
            } else {
                ui::empty_state(
                    t!("data-no-match-title"),
                    t!("data-no-match-body", filter = filter),
                    vec![
                        Button::new("empty-clear-filter")
                            .icon(IconName::FunnelX)
                            .map(|b| ui::label_font(b, cx))
                            .label(t!("data-clear-filter"))
                            .on_click(cx.listener(|this, _, w, cx| this.clear_filter(w, cx)))
                            .into_any_element(),
                    ],
                    cx,
                )
            };
            // Below the column headers, which stay visible (and sortable) above it.
            body = body.child(
                div()
                    .absolute()
                    .top(px(EMPTY_STATE_TOP))
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .child(state),
            );
        }
        if let Some(alt) = &self.alt {
            body = div().flex_1().min_h_0().child(alt.clone());
        }
        let detail = self.render_detail(cx);
        root.child(bar)
            .child(body)
            .child(self.aggregates.clone())
            .child(status_bar)
            .children(detail)
    }
}

/// Height of the grid's column header row, which the empty state leaves uncovered.
const EMPTY_STATE_TOP: f32 = 34.;

/// What the empty filter bar shows, with the keys that work in it.
fn filter_placeholder(example: Option<&str>, cx: &gpui_kit::App) -> String {
    let mut keys = vec![t!("data-filter-apply")];
    if let Some(revert) = shown("RevertFilter", Area::FilterBar, cx) {
        keys.push(t!("data-filter-revert", keys = revert));
    }
    let keys = keys.join(", ");
    match example {
        Some(example) => t!("data-filter-placeholder", example = example, keys = keys),
        None => t!("data-filter-placeholder-plain", keys = keys),
    }
}

/// The status line while a cell is edited. Enter belongs to the text field.
fn editing_text(column: &str, ty: &str, cx: &gpui_kit::App) -> String {
    let mut keys = vec![t!("data-editing-keep")];
    if let Some(next) = shown("CommitAndNext", Area::CellEditor, cx) {
        keys.push(t!("data-editing-next", keys = next));
    }
    if let Some(cancel) = shown("CancelCellEdit", Area::CellEditor, cx) {
        keys.push(t!("data-editing-cancel", keys = cancel));
    }
    if let Some(open) = shown("OpenCellEditor", Area::DataGrid, cx) {
        keys.push(t!("data-editing-open", keys = open));
    }
    let keys = keys.join(", ");
    t!("data-editing-cell", column = column, type = ty, keys = keys)
}

fn fmt_elapsed(d: Duration) -> String {
    format!("{} ms", d.as_millis())
}

/// The action of opening `object`'s tab (ADR-080).
pub(crate) fn open_action(object: &RelationRef) -> ActionTag {
    ActionTag::new(t!(
        "action-open",
        target = format!("{}.{}", object.schema, object.name)
    ))
}
