//! `PagedTableDelegate`: table data fetched on demand, one page at a time.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::InputState;
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::table::{Column, ColumnSort, TableDelegate, TableState};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Icon, Sizable as _, h_flex};
use gpui_kit::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, SharedString, Styled as _, Task, Window, px,
};
use saveslot_core::{
    CellRange, CopyValue, CoreError, DEFAULT_PAGE_SIZE, Dir, KEEP_PAGES, PREFETCH_PAGES,
    PageRequest, RelationRef, ResultSet, TableColumn, TypeClass, classify, pages_to_evict,
    pages_to_load, primary_key,
};
use saveslot_pg::{DriverRuntime, SessionHandle};

mod editing;

use super::cell::{GridCell, build_cells, render_cell, render_placeholder};
use crate::actions::*;
use crate::i18n::t;
pub use editing::EditBuffer;

struct Page {
    cells: Vec<Vec<GridCell>>,
    raw: Arc<ResultSet>,
}

/// A request waiting for its first page: the old results stay on screen until it succeeds.
struct Staged {
    generation: u64,
    filter: Option<String>,
    order: Vec<(String, Dir)>,
}

/// What the status line needs.
#[derive(Debug, Clone)]
pub struct StatusInfo {
    pub rows_label: String,
    pub showing: Option<Range<usize>>,
    pub elapsed: Option<Duration>,
    pub busy: bool,
    pub exact: Option<i64>,
}

pub struct PagedTableDelegate {
    pub table: RelationRef,
    pub meta: Vec<TableColumn>,
    shown: Vec<usize>,
    classes: Vec<TypeClass>,
    session: SessionHandle,
    runtime: Arc<DriverRuntime>,
    pub filter: Option<String>,
    pub order: Vec<(String, Dir)>,
    pub show_hidden: bool,
    pub page_size: usize,
    pages: BTreeMap<usize, Page>,
    loading: HashMap<usize, Task<()>>,
    generation: u64,
    staged: Option<Staged>,
    estimate: Option<i64>,
    pub exact_count: Option<i64>,
    end_row: Option<usize>,
    pub last_elapsed: Option<Duration>,
    /// Error from the last (staged) request, e.g. a bad filter. Previous results stay visible.
    pub error: Option<SharedString>,
    visible: Range<usize>,
    pub anchor: Option<(usize, usize)>,
    pub focus: Option<(usize, usize)>,
    widths: BTreeMap<String, f32>,
    /// Page requests issued (for tests and the status line).
    pub requests_issued: usize,
    /// Pending edits (design §10).
    pub edit: EditBuffer,
}

impl PagedTableDelegate {
    pub fn new(
        table: RelationRef,
        meta: Vec<TableColumn>,
        estimate: Option<i64>,
        session: SessionHandle,
        runtime: Arc<DriverRuntime>,
        widths: BTreeMap<String, f32>,
    ) -> Self {
        let mut this = Self {
            table,
            meta,
            shown: Vec::new(),
            classes: Vec::new(),
            session,
            runtime,
            filter: None,
            order: Vec::new(),
            show_hidden: false,
            page_size: DEFAULT_PAGE_SIZE,
            pages: BTreeMap::new(),
            loading: HashMap::new(),
            generation: 0,
            staged: None,
            estimate,
            exact_count: None,
            end_row: None,
            last_elapsed: None,
            error: None,
            visible: 0..0,
            anchor: None,
            focus: None,
            widths,
            requests_issued: 0,
            edit: EditBuffer::default(),
        };
        this.recompute_shown();
        this
    }

    fn recompute_shown(&mut self) {
        self.shown = self
            .meta
            .iter()
            .enumerate()
            .filter(|(_, c)| self.show_hidden || !c.hidden)
            .map(|(i, _)| i)
            .collect();
        self.classes = self
            .shown
            .iter()
            .map(|i| classify(&self.meta[*i].type_name))
            .collect();
    }

    /// True once the server has said there are no rows (and no new row is being typed).
    pub fn known_empty(&self) -> bool {
        self.end_row == Some(0) && self.n_new() == 0
    }

    /// Names of the columns the grid shows, in order (what an export of this view contains).
    pub fn export_columns(&self) -> Vec<String> {
        self.shown
            .iter()
            .map(|i| self.meta[*i].name.clone())
            .collect()
    }

    pub(super) fn shown_len(&self) -> usize {
        self.shown.len()
    }

    pub fn has_hidden_columns(&self) -> bool {
        self.meta.iter().any(|c| c.hidden)
    }

    pub fn column_name(&self, col: usize) -> Option<&str> {
        self.shown.get(col).map(|i| self.meta[*i].name.as_str())
    }

    pub fn column_meta(&self, col: usize) -> Option<&TableColumn> {
        self.shown.get(col).map(|i| &self.meta[*i])
    }

    pub fn column_class(&self, col: usize) -> TypeClass {
        self.classes.get(col).copied().unwrap_or(TypeClass::Other)
    }

    pub fn headers(&self) -> Vec<String> {
        self.shown
            .iter()
            .map(|i| self.meta[*i].name.clone())
            .collect()
    }

    pub fn classes(&self) -> &[TypeClass] {
        &self.classes
    }

    pub fn is_loading(&self) -> bool {
        !self.loading.is_empty() || self.staged.is_some()
    }

    // ---- requests ----------------------------------------------------------------------------

    fn make_request(
        &self,
        filter: &Option<String>,
        order: &[(String, Dir)],
        page: usize,
    ) -> PageRequest {
        PageRequest {
            table: self.table.clone(),
            // Hidden identity columns (CockroachDB `rowid`) ride along so rows can be keyed for editing.
            columns: {
                let mut c = self.headers();
                c.extend(self.extra_identity_columns());
                c
            },
            order: order.to_vec(),
            default_order: primary_key(&self.meta)
                .iter()
                .map(|c| c.name.clone())
                .collect(),
            filter: filter.clone(),
            limit: self.page_size as u32,
            offset: (page * self.page_size) as u64,
        }
    }

    fn spawn_fetch(
        &mut self,
        page: usize,
        req: PageRequest,
        generation: u64,
        cx: &mut Context<TableState<Self>>,
    ) -> Task<()> {
        self.requests_issued += 1;
        let (session, meta) = (self.session.clone(), self.meta.clone());
        cx.spawn(async move |this, cx| {
            let res = session.fetch_page(&req, &meta).await;
            this.update(cx, |t, cx| {
                t.delegate_mut().on_page(generation, page, res, cx)
            })
            .ok();
        })
    }

    pub fn load_page(&mut self, page: usize, cx: &mut Context<TableState<Self>>) {
        if self.pages.contains_key(&page)
            || self.loading.contains_key(&page)
            || self.staged.is_some()
        {
            return;
        }
        let req = self.make_request(&self.filter.clone(), &self.order.clone(), page);
        let task = self.spawn_fetch(page, req, self.generation, cx);
        self.loading.insert(page, task);
        cx.notify();
    }

    /// Load the pages around the viewport and evict the far ones.
    pub fn ensure_pages(&mut self, cx: &mut Context<TableState<Self>>) {
        let have: BTreeSet<usize> = self
            .pages
            .keys()
            .chain(self.loading.keys())
            .copied()
            .collect();
        let last_page = self.end_row.map(|e| e.saturating_sub(1) / self.page_size);
        let want = pages_to_load(
            self.visible.clone(),
            self.page_size,
            PREFETCH_PAGES,
            last_page,
            &have,
        );
        for p in want {
            self.load_page(p, cx);
        }
        let loaded: BTreeSet<usize> = self.pages.keys().copied().collect();
        for p in pages_to_evict(&loaded, self.visible.clone(), self.page_size, KEEP_PAGES) {
            self.pages.remove(&p);
        }
    }

    fn on_page(
        &mut self,
        generation: u64,
        page: usize,
        res: Result<(Arc<ResultSet>, Duration), CoreError>,
        cx: &mut Context<TableState<Self>>,
    ) {
        // A response for a request that was superseded (sort/filter change, cancel) is ignored.
        let staged_match = self
            .staged
            .as_ref()
            .is_some_and(|s| s.generation == generation);
        if generation != self.generation && !staged_match {
            return;
        }
        match res {
            Ok((rs, elapsed)) => {
                if staged_match {
                    let st = self
                        .staged
                        .take()
                        .expect("staged is Some: `staged_match` was computed from it above");
                    self.generation = st.generation;
                    self.filter = st.filter;
                    self.order = st.order;
                    self.pages.clear();
                    self.loading.clear();
                    self.end_row = None;
                    self.exact_count = None;
                    if self.filter.is_some() {
                        // The table-wide estimate says nothing about a filtered result.
                        self.estimate = None;
                    }
                } else {
                    self.loading.remove(&page);
                }
                let len = rs.rows.len();
                if len < self.page_size {
                    self.end_row = Some(page * self.page_size + len);
                }
                let cells = rs
                    .rows
                    .iter()
                    .map(|r| build_cells(r, &self.classes))
                    .collect();
                self.pages.insert(page, Page { cells, raw: rs });
                self.last_elapsed = Some(elapsed);
                crate::perf::record("page_fetch", elapsed);
                self.error = None;
                cx.notify();
                self.ensure_pages(cx);
            }
            Err(e) => {
                if staged_match {
                    self.staged = None;
                } else {
                    self.loading.remove(&page);
                }
                self.error = Some(error_text(&e).into());
                cx.notify();
            }
        }
    }

    /// Start a new request (sort and/or filter). The old rows stay visible until page 0 of the new
    /// request arrives; a failure keeps them and sets `error`.
    pub fn reload(
        &mut self,
        filter: Option<String>,
        order: Vec<(String, Dir)>,
        cx: &mut Context<TableState<Self>>,
    ) {
        self.generation += 1;
        let generation = self.generation;
        // Everything in flight belongs to the old request: drop it.
        self.loading.clear();
        self.error = None;
        let req = self.make_request(&filter, &order, 0);
        self.staged = Some(Staged {
            generation,
            filter,
            order,
        });
        let task = self.spawn_fetch(0, req, generation, cx);
        self.loading.insert(0, task);
        cx.notify();
    }

    pub fn refresh(&mut self, cx: &mut Context<TableState<Self>>) {
        self.reload(self.filter.clone(), self.order.clone(), cx);
    }

    /// Drop in-flight loads and cancel the server-side statement.
    pub fn cancel(&mut self, cx: &mut Context<TableState<Self>>) {
        if !self.is_loading() {
            return;
        }
        self.generation += 1;
        self.staged = None;
        self.loading.clear();
        let (session, rt) = (self.session.clone(), self.runtime.clone());
        cx.spawn(async move |_, _| {
            let _ = session
                .cancel_until_idle(&rt, std::time::Duration::from_secs(15))
                .await;
        })
        .detach();
        cx.notify();
    }

    pub fn set_show_hidden(&mut self, show: bool, cx: &mut Context<TableState<Self>>) {
        if self.show_hidden == show {
            return;
        }
        self.show_hidden = show;
        self.recompute_shown();
        self.anchor = None;
        self.focus = None;
        // Column set changed: reload with the new column list.
        self.refresh(cx);
    }

    // ---- counts / status ----------------------------------------------------------------------

    pub fn set_exact_count(&mut self, n: Option<i64>) {
        self.exact_count = n;
        if let Some(n) = n {
            self.end_row = Some(n as usize);
        }
    }

    fn loaded_end(&self) -> usize {
        self.pages
            .iter()
            .map(|(p, pg)| p * self.page_size + pg.cells.len())
            .max()
            .unwrap_or(0)
    }

    pub(super) fn total_rows(&self) -> usize {
        if let Some(e) = self.end_row {
            return e;
        }
        let lower = self.loaded_end();
        match self.estimate {
            Some(est) if (est as usize) > lower => est as usize,
            // Unknown or underestimated: keep one more page scrollable until a short page shows the end.
            _ => {
                lower
                    + if self.pages.is_empty() {
                        0
                    } else {
                        self.page_size
                    }
            }
        }
    }

    pub fn status(&self) -> StatusInfo {
        let end = self.end_row;
        let rows_label = match (self.exact_count, end, self.estimate) {
            (Some(n), _, _) => format!("{} rows", saveslot_core::group_digits(n)),
            (None, Some(n), _) => format!("{} rows", saveslot_core::group_digits(n as i64)),
            (None, None, Some(e)) => format!("≈ {} rows", saveslot_core::group_digits(e)),
            _ => "rows: unknown".to_owned(),
        };
        let showing = if self.visible.is_empty() {
            None
        } else {
            Some(self.visible.start..self.visible.end.min(self.total_rows()))
        };
        StatusInfo {
            rows_label,
            showing,
            elapsed: self.last_elapsed,
            busy: self.is_loading(),
            exact: self.exact_count,
        }
    }

    // ---- selection ----------------------------------------------------------------------------

    pub fn range(&self) -> Option<CellRange> {
        Some(CellRange::from_corners(self.anchor?, self.focus?))
    }

    pub fn select_cell(&mut self, row: usize, col: usize, extend: bool) {
        if extend && self.anchor.is_some() {
            self.focus = Some((row, col));
        } else {
            self.anchor = Some((row, col));
            self.focus = Some((row, col));
        }
    }

    /// Shift+arrow: move the focus corner; returns it so the caller can scroll to it.
    pub fn extend_selection(&mut self, delta: (isize, isize)) -> Option<(usize, usize)> {
        let focus = self.focus.or(self.anchor)?;
        if self.anchor.is_none() {
            self.anchor = Some(focus);
        }
        let next = saveslot_core::step_cell(
            focus,
            delta,
            self.total_rows() + self.n_new(),
            self.shown.len(),
        );
        self.focus = Some(next);
        Some(next)
    }

    fn page_row(&self, row: usize) -> Option<(&Page, usize)> {
        let p = self.pages.get(&(row / self.page_size))?;
        let i = row % self.page_size;
        (i < p.cells.len()).then_some((p, i))
    }

    /// Text of a display cell (pending edits applied); `None` when its page is not loaded.
    pub fn raw_value(&self, row: usize, col: usize) -> Option<CopyValue> {
        self.effective_value(row, col)
    }

    /// Values of a range. `Err(row)` names the first row whose page is not loaded.
    pub fn values(&self, range: CellRange) -> Result<Vec<Vec<CopyValue>>, usize> {
        range
            .row_range()
            .map(|r| {
                range
                    .col_range()
                    .map(|c| self.raw_value(r, c).ok_or(r))
                    .collect::<Result<Vec<_>, _>>()
            })
            .collect()
    }

    // ---- widths -------------------------------------------------------------------------------

    pub fn column_widths(&self) -> BTreeMap<String, f32> {
        self.widths.clone()
    }

    pub fn remember_widths(&mut self, widths: &[Pixels]) {
        for (i, w) in widths.iter().enumerate() {
            if let Some(n) = self.column_name(i).map(str::to_owned) {
                self.widths.insert(n, (*w).into());
            }
        }
    }

    fn default_width(&self, col: usize) -> f32 {
        if let Some(w) = self.column_name(col).and_then(|n| self.widths.get(n)) {
            return w.clamp(60., 1200.);
        }
        let by_type: f32 = match self.column_class(col) {
            TypeClass::Number => 110.,
            TypeClass::Bool => 80.,
            TypeClass::Timestamp => 190.,
            TypeClass::Interval => 150.,
            TypeClass::Json | TypeClass::Array => 220.,
            TypeClass::Bytea => 200.,
            TypeClass::Text | TypeClass::Other => 180.,
        };
        let header = self.column_name(col).map_or(0, |n| n.chars().count()) as f32 * 8. + 70.;
        by_type.max(header).clamp(60., 400.)
    }
}

pub fn error_text(e: &CoreError) -> String {
    match e {
        CoreError::Db(d) => {
            let mut s = format!("{} (SQLSTATE {})", d.message, d.sqlstate);
            if let Some(h) = &d.hint {
                s.push_str(" – ");
                s.push_str(h);
            }
            s
        }
        other => other.to_string(),
    }
}

/// The in-cell editor: the table's selection outline is its only frame (the input's own border and
/// focus ring sit inside the cell padding and read as a second box), the text stays where the
/// cell's text was, and a button carries on in the full editor.
fn render_editor(input: &Entity<InputState>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let expand = Button::new("cell-editor-expand")
        .xsmall()
        .ghost()
        .icon(IconName::Maximize)
        .tooltip(t!("data-open-cell-editor"))
        .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenCellEditor), cx));
    gpui_kit::div()
        .size_full()
        .key_context(crate::keymap::CTX_CELL_EDIT)
        .bg(theme.background)
        .child(
            gpui_kit::component::input::Input::new(input)
                .appearance(false)
                .small()
                .h_full()
                .pl_2()
                .pr(px(2.))
                .suffix(expand),
        )
        .into_any_element()
}

impl TableDelegate for PagedTableDelegate {
    fn columns_count(&self, _: &App) -> usize {
        self.shown.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.total_rows() + self.n_new()
    }

    fn column(&self, ix: usize, _: &App) -> Column {
        let m = &self.meta[self.shown[ix]];
        let sort = match self.order.first() {
            Some((n, Dir::Asc)) if *n == m.name => ColumnSort::Ascending,
            Some((n, Dir::Desc)) if *n == m.name => ColumnSort::Descending,
            _ => ColumnSort::Default,
        };
        let mut c = Column::new(m.name.clone(), m.name.clone())
            .width(px(self.default_width(ix)))
            .min_width(px(60.))
            .max_width(px(1200.))
            .sort(sort)
            .movable(true)
            .resizable(true);
        if self.column_class(ix).right_aligned() {
            c = c.text_right();
        }
        c
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        let Some(name) = self.column_name(col_ix).map(str::to_owned) else {
            return;
        };
        let order = match sort {
            ColumnSort::Default => vec![],
            ColumnSort::Ascending => vec![(name, Dir::Asc)],
            ColumnSort::Descending => vec![(name, Dir::Desc)],
        };
        let pending = self.pending_count();
        if pending > 0 {
            // Re-sorting reloads the rows: ask before dropping pending edits.
            let me = cx.entity();
            gpui_kit::component::WindowExt::open_alert_dialog(window, cx, move |alert, _, _| {
                let (me, order) = (me.clone(), order.clone());
                alert
                    .title("Pending changes")
                    .description(format!(
                        "Sorting reloads the table and discards {pending} pending change(s)."
                    ))
                    .ok_text("Discard and sort")
                    .show_cancel(true)
                    .on_ok(move |_, _, cx| {
                        me.update(cx, |t, tcx| {
                            t.delegate_mut().discard_changes();
                            let filter = t.delegate().filter.clone();
                            t.delegate_mut().reload(filter, order.clone(), tcx);
                        });
                        true
                    })
            });
            return;
        }
        self.reload(self.filter.clone(), order, cx);
    }

    fn fit_column(
        &mut self,
        col_ix: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> Option<Pixels> {
        // Header + loaded sample, ~7px per character, clamped to [60, 400].
        let header = self.column_name(col_ix)?.chars().count();
        let sample = self
            .pages
            .values()
            .flat_map(|p| p.cells.iter().take(200))
            .filter_map(|r| r.get(col_ix))
            .map(|c| c.text.chars().count())
            .max()
            .unwrap_or(0);
        Some(px(
            (header.max(sample.min(60)) as f32 * 7. + 24.).clamp(60., 400.)
        ))
    }

    fn render_th(
        &mut self,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let m = &self.meta[self.shown[col_ix]];
        let muted = cx.theme().muted_foreground;
        let mut h = h_flex().gap_1().w_full().overflow_hidden();
        if m.pk_position.is_some() {
            h = h.child(Icon::new(IconName::KeyRound).size_3().text_color(muted));
        }
        h.child(Label::new(m.name.clone())).child(
            Label::new(m.type_name.clone())
                .text_color(muted)
                .text_size(px(10.)),
        )
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let in_range = self.range().is_some_and(|r| r.contains(row_ix, col_ix));
        let editing = self
            .edit
            .editing
            .as_ref()
            .filter(|e| e.row == row_ix && e.col == col_ix)
            .map(|e| e.input.clone());
        let inner = match (editing, self.cell_view(row_ix, col_ix)) {
            (Some(input), _) => render_editor(&input, cx),
            (None, Some(v)) => render_cell(&v.cell, &v.state, in_range, cx),
            (None, None) => render_placeholder(row_ix, cx),
        };
        // Shift+click extends the range; a plain click starts a new one.
        gpui_kit::div().size_full().child(inner).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |t, ev: &gpui_kit::MouseDownEvent, _, cx| {
                t.delegate_mut()
                    .select_cell(row_ix, col_ix, ev.modifiers.shift);
                cx.notify();
            }),
        )
    }

    fn visible_rows_changed(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        // Paged rows start after the pinned new rows.
        let n = self.n_new();
        self.visible = range.start.saturating_sub(n)..range.end.saturating_sub(n);
        self.ensure_pages(cx);
    }

    /// Nothing: the data tab draws its own empty state over the grid (with what to do next), and
    /// the table's built-in icon would sit on top of it.
    fn render_empty(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        gpui_kit::div()
    }

    fn loading(&self, _: &App) -> bool {
        // Only the very first load shows the table's own loading state.
        self.pages.is_empty() && self.is_loading() && self.error.is_none()
    }

    fn context_menu(
        &mut self,
        _row: usize,
        menu: PopupMenu,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        let mut m = menu
            .menu("Copy", Box::new(CopySelection))
            .menu("Copy with headers", Box::new(CopyWithHeaders))
            .menu("Copy as CSV", Box::new(CopyAsCsv))
            .menu("Copy as JSON", Box::new(CopyAsJson))
            .menu("Copy as SQL IN (…)", Box::new(CopyAsSqlIn))
            .menu("Inspect cell", Box::new(InspectCell));
        if self.is_editable() {
            m = m
                .menu("Edit cell", Box::new(EditCell))
                .menu("Set NULL", Box::new(SetNull))
                .menu("Set DEFAULT (new rows)", Box::new(SetDefault))
                .menu("Revert cell", Box::new(RevertCell))
                .menu("Revert row", Box::new(RevertRow))
                .menu("Delete row", Box::new(DeleteRow))
                .menu("Insert row", Box::new(InsertRow));
        }
        if self.has_hidden_columns() {
            m = m.menu(
                if self.show_hidden {
                    "Hide hidden columns"
                } else {
                    "Show hidden columns"
                },
                Box::new(ToggleHiddenColumns),
            );
        }
        m
    }

    fn cell_label(&self, row: usize, col: usize, _: &App) -> Option<SharedString> {
        let name = self.column_name(col)?;
        let v = match self.raw_value(row, col)? {
            Some(v) => v,
            None => "NULL".to_owned(),
        };
        Some(format!("{name}: {v}").into())
    }

    fn row_label(&self, row: usize, _: &App) -> Option<SharedString> {
        Some(format!("Row {}", row + 1).into())
    }

    fn cell_text(&self, row: usize, col: usize, _: &App) -> String {
        self.raw_value(row, col).flatten().unwrap_or_default()
    }
}
