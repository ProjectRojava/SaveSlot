//! The Data sub-view of a table tab: filter bar, grid, status line, copy and inspector.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::table::{DataTable, TableEvent, TableState};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{
    Disableable as _, Icon, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, AppContext as _, ClipboardItem, Context, Entity, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
};
use saveslot_core::{
    CellRange, RelationRef, format_csv, format_json, format_range, format_sql_in_list, format_tsv,
};
use saveslot_pg::SessionHandle;

mod edit;

use crate::actions::*;
use crate::grid::PagedTableDelegate;
use crate::i18n::t;
use crate::inspector::Inspector;
use crate::keymap::{CTX_DATA_FILTER, CTX_DATA_GRID};
use crate::notify::{Notice, Severity, notify};
use crate::profile_connections::ProfileConnections;
use crate::state::AppState;
use crate::ui;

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
    filter: Entity<InputState>,
    applied_filter: String,
    show_recent: bool,
    count_task: Option<Task<()>>,
    counting: bool,
    key: String,
    focus: FocusHandle,
    init_task: Option<Task<()>>,
    /// Describing the table again after it failed (Retry on the read-only bar).
    describe_task: Option<Task<()>>,
    /// Subscription to the in-cell editor while a cell is being edited.
    edit_sub: Option<Subscription>,
    review_sub: Option<Subscription>,
    notified_read_only: bool,
    applying: bool,
    apply_task: Option<Task<()>>,
    last_apply: Option<saveslot_core::ApplyOutcome>,
    last_edit_error: Option<String>,
    _subs: Vec<Subscription>,
}

impl DataTab {
    pub fn new(
        conns: Entity<ProfileConnections>,
        tab_id: u64,
        object: RelationRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| {
            InputState::new(window, cx).placeholder("WHERE …  (Enter to apply, Esc to revert)")
        });
        let sub = cx.subscribe_in(&filter, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.apply_filter(window, cx);
            }
        });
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
            applied_filter: String::new(),
            show_recent: false,
            count_task: None,
            counting: false,
            key,
            focus: cx.focus_handle(),
            init_task: None,
            describe_task: None,
            edit_sub: None,
            review_sub: None,
            notified_read_only: false,
            applying: false,
            apply_task: None,
            last_apply: None,
            last_edit_error: None,
            _subs: vec![sub],
        };
        this.init(window, cx);
        this
    }

    /// Open the dedicated data session, read the column metadata and build the grid.
    fn init(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let object = self.object.clone();
        let (profile, password) = self.conns.read(cx).connection_params(&object.database);
        let rt = cx.global::<AppState>().runtime.clone();
        self.init_task = Some(cx.spawn_in(window, async move |this, cx| {
            let session = match SessionHandle::connect(&rt, &profile, password).await {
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
            let cols = session.table_columns(&object.schema, &object.name).await;
            // The full description decides editability; the grid still works without it (read-only).
            let described = std::time::Instant::now();
            let desc = session
                .describe_table(&object.database, &object.schema, &object.name)
                .await
                .map_err(|e| crate::grid::error_text(&e).to_string());
            crate::perf::since("describe", described);
            let estimate = session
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
                Ok(cols) => t.finish_init(session, cols, estimate, desc, window, cx),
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
        let (rt, widths, recent) = {
            let st = cx.global::<AppState>();
            (
                st.runtime.clone(),
                st.settings
                    .state
                    .column_widths
                    .get(&self.key)
                    .cloned()
                    .unwrap_or_default(),
                st.settings
                    .state
                    .recent_filters
                    .get(&self.key)
                    .cloned()
                    .unwrap_or_default(),
            )
        };
        let _ = recent;
        self.conns.update(cx, |c, cx| {
            c.register_data_session(self.tab_id, session.clone(), cx)
        });
        self.session = Some(session.clone());
        let read_only_profile = self.conns.read(cx).profile.read_only || session.info().read_only;
        let mut delegate =
            PagedTableDelegate::new(self.object.clone(), cols, estimate, session, rt, widths);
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
        let state = cx.new(|cx| TableState::new(delegate, window, cx).cell_selectable(true));
        self._subs
            .push(cx.subscribe_in(&state, window, Self::on_table_event));
        self._subs.push(cx.observe(&state, |_, _, cx| cx.notify()));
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

    /// Empty the filter and show every row again.
    fn clear_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter.update(cx, |s, cx| s.set_value("", window, cx));
        self.set_filter(String::new(), cx);
    }

    /// Export the table with the grid's current columns, filter and sort (not the page window).
    pub fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(table) = self.table().cloned() else {
            return;
        };
        let (columns, order, filter, count) = {
            let d = table.read(cx).delegate();
            (
                d.export_columns(),
                d.order.clone(),
                d.filter.clone(),
                d.exact_count,
            )
        };
        let sql = match saveslot_core::build_export_query(&self.object, &columns, &order, &filter) {
            Ok(s) => s,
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
            sql,
            cx,
        );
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
        matches!(self.phase, Phase::Failed(_))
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
            _ => {}
        }
    }

    // ---- filter ------------------------------------------------------------------------------

    pub fn apply_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.filter.read(cx).value().to_string();
        self.guard_pending(
            window,
            cx,
            std::rc::Rc::new(move |t, _, cx| t.set_filter(text.clone(), cx)),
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
            let key = self.key.clone();
            let recent = cx
                .global_mut::<AppState>()
                .settings
                .state
                .recent_filters
                .entry(key)
                .or_default();
            recent.retain(|x| x != f);
            recent.insert(0, f.clone());
            recent.truncate(10);
        }
        self.show_recent = false;
        table.update(cx, |t, cx| {
            let order = t.delegate().order.clone();
            t.delegate_mut().reload(filter, order, cx);
        });
        cx.notify();
    }

    fn revert_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let t = self.applied_filter.clone();
        self.filter.update(cx, |s, cx| s.set_value(t, window, cx));
    }

    pub fn recent_filters(&self, cx: &gpui_kit::App) -> Vec<String> {
        cx.global::<AppState>()
            .settings
            .state
            .recent_filters
            .get(&self.key)
            .cloned()
            .unwrap_or_default()
    }

    // ---- counting ------------------------------------------------------------------------------

    fn count_exact(&mut self, cx: &mut Context<Self>) {
        let (Some(session), Some(table)) = (self.session.clone(), self.table().cloned()) else {
            return;
        };
        if self.counting {
            return;
        }
        let filter = (!self.applied_filter.is_empty()).then(|| self.applied_filter.clone());
        let object = self.object.clone();
        self.counting = true;
        self.count_task = Some(cx.spawn(async move |this, cx| {
            let res = session.count_exact(&object, &filter).await;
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
                let rt = cx.global::<AppState>().runtime.clone();
                cx.spawn(async move |_, _| {
                    let _ = s
                        .cancel_until_idle(&rt, std::time::Duration::from_secs(15))
                        .await;
                })
                .detach();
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

    /// Text for the clipboard in `format`, or a message why it is not available.
    pub fn copy_text(&self, format: CopyFormat, cx: &gpui_kit::App) -> Result<String, String> {
        let t = self.table().ok_or("The table is still loading.")?.read(cx);
        let d = t.delegate();
        let range = self.selection(cx).ok_or("Select a cell first.")?;
        let rows = d
            .values(range)
            .map_err(|r| format!("Row {} is not loaded yet; scroll to it first.", r + 1))?;
        let headers: Vec<String> =
            d.headers()[*range.col_range().start()..=*range.col_range().end()].to_vec();
        let classes = &d.classes()[*range.col_range().start()..=*range.col_range().end()];
        Ok(match format {
            CopyFormat::Tsv => format_tsv(None, &rows),
            CopyFormat::TsvWithHeaders => format_tsv(Some(&headers), &rows),
            CopyFormat::Csv => format_csv(Some(&headers), &rows),
            CopyFormat::Json => format_json(&headers, classes, &rows),
            CopyFormat::SqlIn => {
                if headers.len() != 1 {
                    return Err("Copy as SQL IN (…) needs a single column selected.".into());
                }
                let col: Vec<_> = rows.iter().map(|r| r[0].clone()).collect();
                format_sql_in_list(classes[0], &col)
            }
        })
    }

    pub fn copy(&mut self, format: CopyFormat, window: &mut Window, cx: &mut Context<Self>) {
        match self.copy_text(format, cx) {
            Ok(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            Err(m) => notify(window, cx, Notice::new(Severity::Info, "Copy", m)),
        }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyFormat {
    Tsv,
    TsvWithHeaders,
    Csv,
    Json,
    SqlIn,
}

impl Focusable for DataTab {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DataTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let border = cx.theme().border;
        let root = v_flex()
            .id(("data-tab", self.tab_id))
            .key_context(CTX_DATA_GRID)
            .track_focus(&self.focus)
            .size_full()
            .on_action(
                cx.listener(|this, _: &CopySelection, w, cx| this.copy(CopyFormat::Tsv, w, cx)),
            )
            .on_action(cx.listener(|this, _: &CopyWithHeaders, w, cx| {
                this.copy(CopyFormat::TsvWithHeaders, w, cx)
            }))
            .on_action(cx.listener(|this, _: &CopyAsCsv, w, cx| this.copy(CopyFormat::Csv, w, cx)))
            .on_action(
                cx.listener(|this, _: &CopyAsJson, w, cx| this.copy(CopyFormat::Json, w, cx)),
            )
            .on_action(
                cx.listener(|this, _: &CopyAsSqlIn, w, cx| this.copy(CopyFormat::SqlIn, w, cx)),
            )
            .on_action(cx.listener(|this, _: &InspectCell, w, cx| this.inspect(w, cx)))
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
                if k.modifiers.control
                    || k.modifiers.alt
                    || k.modifiers.platform
                    || this.filter.read(cx).focus_handle(cx).is_focused(w)
                {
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
                return root.child(
                    v_flex()
                        .gap_1()
                        .p_4()
                        .child(Label::new("Could not open the table").text_color(danger))
                        .child(Label::new(msg.clone())),
                );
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
            self.recent_filters(cx)
        } else {
            Vec::new()
        };

        let warning = cx.theme().warning;
        // Row 1: what is shown (filter) and what can be done with it (refresh, export).
        let mut bar =
            v_flex()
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
                                .child(Input::new(&self.filter).small().prefix(
                                    Icon::new(IconName::Funnel).size_3().text_color(muted),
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
                            ui::action_button(
                                "export",
                                IconName::Download,
                                t!("data-export"),
                                &ExportData,
                            )
                            .on_click(cx.listener(|this, _, w, cx| this.export(w, cx))),
                        ),
                );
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
                        .on_click(cx.listener(|this, _, w, cx| this.delete_row(w, cx))),
                    )
                    .child(ui::spacer());
                if pending > 0 {
                    edit_row = edit_row
                        .child(ui::badge(t!("data-pending", count = pending), warning))
                        .child(
                            Button::new("discard")
                                .small()
                                .ghost()
                                .label(t!("data-discard"))
                                .tooltip_with_action(t!("data-discard"), &DiscardChanges, None)
                                .on_click(cx.listener(|this, _, w, cx| {
                                    this.guard_pending(w, cx, std::rc::Rc::new(|_, _, _| {}));
                                })),
                        )
                        .child(
                            Button::new("review")
                                .small()
                                .primary()
                                .icon(IconName::Check)
                                .label(t!("data-review-apply"))
                                .tooltip_with_action(t!("data-review-apply"), &ApplyChanges, None)
                                .loading(self.applying)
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

        let showing = status.showing.clone().map(format_range);
        let mut status_bar = h_flex()
            .flex_shrink_0()
            .gap(ui::space::MD)
            .px(ui::space::MD)
            .h(ui::FOOTER_HEIGHT)
            .border_t_1()
            .border_color(border)
            .bg(cx.theme().tab_bar)
            .text_size(ui::text::SM)
            .text_color(muted)
            .child(
                div()
                    .text_color(cx.theme().foreground)
                    .child(status.rows_label.clone()),
            );
        if let Some(s) = showing {
            status_bar = status_bar.child(if status.approximate_position {
                div()
                    .id("showing-approx")
                    .child(t!("data-showing-approx", range = s))
                    .tooltip(|window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(t!("data-showing-approx-tip"))
                            .build(window, cx)
                    })
                    .into_any_element()
            } else {
                div()
                    .child(t!("data-showing", range = s))
                    .into_any_element()
            });
        }
        if let Some(e) = status.elapsed {
            status_bar = status_bar.child(
                h_flex()
                    .gap(ui::space::XS)
                    .child(Icon::new(IconName::Clock).size_3())
                    .child(fmt_elapsed(e)),
            );
        }
        if status.busy || self.counting {
            status_bar = status_bar.child(Spinner::new().xsmall()).child(
                Button::new("cancel-load")
                    .xsmall()
                    .ghost()
                    .label(t!("data-cancel-load"))
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_load(cx))),
            );
        }
        status_bar = status_bar.child(ui::spacer());
        // The editor's keys are not visible anywhere else while it is open.
        if let Some((column, ty)) = editing {
            status_bar = status_bar.child(
                div()
                    .truncate()
                    .child(t!("data-editing-cell", column = column, type = ty)),
            );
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
        status_bar = status_bar.child(
            ui::icon_button("count", IconName::Sigma, t!("data-count-exact"))
                .xsmall()
                .disabled(self.counting || status.exact.is_some())
                .on_click(cx.listener(|this, _, _, cx| this.count_exact(cx))),
        );

        let empty = table.read(cx).delegate().known_empty();
        let mut body = div().flex_1().relative().child(DataTable::new(&table));
        if empty {
            let filter = self.applied_filter.trim().to_owned();
            let state = if filter.is_empty() {
                let add: Vec<AnyElement> = editable
                    .then(|| {
                        Button::new("empty-add-row")
                            .primary()
                            .icon(IconName::Plus)
                            .label(t!("data-add-row"))
                            .tooltip_with_action(t!("data-add-row"), &InsertRow, None)
                            .on_click(cx.listener(|this, _, w, cx| this.insert_row(w, cx)))
                            .into_any_element()
                    })
                    .into_iter()
                    .collect();
                ui::empty_state(
                    IconName::Inbox,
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
                    IconName::SearchX,
                    t!("data-no-match-title"),
                    t!("data-no-match-body", filter = filter),
                    vec![
                        Button::new("empty-clear-filter")
                            .icon(IconName::FunnelX)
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
        root.child(bar).child(body).child(status_bar)
    }
}

/// Height of the grid's column header row, which the empty state leaves uncovered.
const EMPTY_STATE_TOP: f32 = 34.;

fn fmt_elapsed(d: Duration) -> String {
    format!("{} ms", d.as_millis())
}
