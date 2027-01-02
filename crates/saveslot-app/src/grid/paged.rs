//! `PagedTableDelegate`: table data fetched on demand, one page at a time.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::InputState;
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::table::{Column, ColumnSort, TableDelegate, TableState};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Icon, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, SharedString, StatefulInteractiveElement as _, Styled as _, Task,
    Window, px,
};
use gpui_kit::{Focusable as _, MouseDownEvent};
use saveslot_core::find::Needle;
use saveslot_core::keymap::Area;
use saveslot_core::timing::ActionTag;
use saveslot_core::{
    CellRange, ColumnFormat, ColumnLayout, CopyValue, CoreError, DEFAULT_PAGE_SIZE, Dir,
    KEEP_PAGES, KeyColumn, KeyValues, PREFETCH_PAGES, PageRequest, RelationRef, ResultSet, Seek,
    TableColumn, TypeClass, ValueFilter, ValueOp, classify, dialect_for, key_order, key_sort,
    key_values, pages_to_evict, pages_to_load, primary_key,
};
use saveslot_pg::{DriverRuntime, SessionHandle};

mod computed;
mod editing;
mod links;

use super::cell::{
    GridCell, RowNumber, build_cells, render_cell, render_link_cell, render_placeholder,
    render_row_number, render_row_number_head, row_number_width,
};
use crate::actions::*;
use crate::i18n::t;
use crate::keymap::with_keys;
pub use editing::EditBuffer;

struct Page {
    cells: Vec<Vec<GridCell>>,
    raw: Arc<ResultSet>,
}

/// `rs` (with columns `from`) with its columns in the order `to`; `None` when a column of `to` is
/// not in `from`.
fn reorder(rs: &ResultSet, from: &[String], to: &[String]) -> Option<ResultSet> {
    let idx = to
        .iter()
        .map(|n| from.iter().position(|m| m == n))
        .collect::<Option<Vec<usize>>>()?;
    Some(ResultSet {
        columns: idx
            .iter()
            .map(|i| rs.columns.get(*i).cloned())
            .collect::<Option<_>>()?,
        rows: rs
            .rows
            .iter()
            .map(|r| {
                idx.iter()
                    .map(|i| r.get(*i).cloned())
                    .collect::<Option<_>>()
            })
            .collect::<Option<_>>()?,
        truncated: rs.truncated,
        command_tag: rs.command_tag.clone(),
    })
}

/// Find in grid (Phase 12i): the term and the loaded cells that match it, in row-major order.
pub struct Find {
    pub needle: Needle,
    pub matches: Vec<(usize, usize)>,
}

/// What a finished fetch needs to file its rows.
struct Fetched {
    page: usize,
    columns: Vec<String>,
    keys: Option<Vec<KeyColumn>>,
    reversed: bool,
    approximate: bool,
}

/// The first and last row keys of a fetched page (ADR-035). Kept after the page is evicted (they
/// are small), so scrolling back seeks from them instead of using OFFSET.
struct PageBounds {
    first: KeyValues,
    last: KeyValues,
    /// The page's row numbers come from a far-jump OFFSET read (directly or by key from one): rows
    /// added or removed between it and the top since then shift them (ADR-035 §6).
    approximate: bool,
}

/// A page request and the keyset order it pages by (`None`: the relation has no row identity, or
/// the sort cannot be keyed, so pages use OFFSET).
struct Planned {
    req: PageRequest,
    keys: Option<Vec<KeyColumn>>,
}

/// A request waiting for its first page: the old results stay on screen until it succeeds.
struct Staged {
    generation: u64,
    filter: Option<String>,
    value_filters: Vec<ValueFilter>,
    order: Vec<(String, Dir)>,
}

/// How many rows the table (with its filters) holds, as far as the grid knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TotalRows {
    /// Counted, or the last page was reached.
    Exact(usize),
    /// From the server's statistics (`pg_class.reltuples` or CockroachDB's table stats).
    Estimate(usize),
    /// No statistics (SQLite, or a filter) and the end has not been reached yet.
    Unknown,
}

/// What the status line needs.
#[derive(Debug, Clone)]
pub struct StatusInfo {
    pub total: TotalRows,
    /// Rows held in memory now. Pages far from the view are dropped, so on a big table this stays
    /// a window of the table rather than growing towards the total.
    pub loaded: usize,
    /// Rows asked for and not yet returned.
    pub fetching: usize,
    pub showing: Option<Range<usize>>,
    pub elapsed: Option<Duration>,
    /// The rows on screen were reached by a far jump, so their row numbers are approximate.
    pub approximate_position: bool,
}

impl StatusInfo {
    /// The total as one phrase: "518 rows", "≈ 518 rows" or "unknown".
    #[cfg(test)]
    pub fn rows_label_for_test(&self) -> String {
        match self.total {
            TotalRows::Exact(n) => format!("{} rows", saveslot_core::group_digits(n as i64)),
            TotalRows::Estimate(n) => format!("≈ {} rows", saveslot_core::group_digits(n as i64)),
            TotalRows::Unknown => "unknown".to_owned(),
        }
    }
}

pub struct PagedTableDelegate {
    pub table: RelationRef,
    pub meta: Vec<TableColumn>,
    /// The virtual columns among `meta`, as `(name, expression)`.
    computed: Vec<(String, String)>,
    shown: Vec<usize>,
    classes: Vec<TypeClass>,
    /// Display formats of the shown columns (from `layout`).
    formats: Vec<Option<ColumnFormat>>,
    /// Column order, hidden and frozen columns and formats (Phase 12i, ADR-043).
    pub layout: ColumnLayout,
    pub find: Option<Find>,
    session: SessionHandle,
    runtime: Arc<DriverRuntime>,
    pub filter: Option<String>,
    /// Filter-by-value conditions, ANDed with `filter` (ADR-037).
    pub value_filters: Vec<ValueFilter>,
    pub order: Vec<(String, Dir)>,
    pub show_hidden: bool,
    pub page_size: usize,
    pages: BTreeMap<usize, Page>,
    bounds: BTreeMap<usize, PageBounds>,
    loading: HashMap<usize, Task<()>>,
    generation: u64,
    staged: Option<Staged>,
    /// The server's estimate for the whole table; [`estimate`](Self::estimate) says when it applies.
    table_estimate: Option<i64>,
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
    /// Pages fetched by OFFSET after the first (for tests: keyset paging should make these rare).
    #[cfg(test)]
    offset_fetches: usize,
    /// Pending edits (design §10).
    pub edit: EditBuffer,
    /// The columns that are foreign keys to another table.
    links: links::Links,
    /// The user action this grid's fetches belong to, and when its last fetch started or landed
    /// (ADR-080).
    action: Option<(ActionTag, Instant)>,
    /// Set by [`refresh_in`](Self::refresh_in): the reload belongs to that action rather than
    /// starting its own.
    action_pinned: bool,
}

/// Fetches closer together than this belong to one scroll.
const SCROLL_GAP: Duration = Duration::from_millis(500);

impl PagedTableDelegate {
    /// The box `render_td` draws for a loaded cell, for reading its style.
    #[cfg(test)]
    pub(crate) fn cell_frame_for_test(
        &self,
        row_ix: usize,
        col_ix: usize,
        cx: &App,
    ) -> Option<gpui_kit::Div> {
        let in_range = self.range().is_some_and(|r| r.contains(row_ix, col_ix));
        let v = self.cell_view(row_ix, col_ix)?;
        Some(super::cell::cell_frame(&v.state, in_range, cx))
    }

    pub fn new(
        table: RelationRef,
        meta: Vec<TableColumn>,
        estimate: Option<i64>,
        session: SessionHandle,
        runtime: Arc<DriverRuntime>,
        widths: BTreeMap<String, f32>,
        layout: ColumnLayout,
    ) -> Self {
        let mut this = Self {
            table,
            meta,
            computed: Vec::new(),
            shown: Vec::new(),
            classes: Vec::new(),
            formats: Vec::new(),
            layout,
            find: None,
            session,
            runtime,
            filter: None,
            value_filters: Vec::new(),
            order: Vec::new(),
            show_hidden: false,
            page_size: DEFAULT_PAGE_SIZE,
            pages: BTreeMap::new(),
            bounds: BTreeMap::new(),
            loading: HashMap::new(),
            generation: 0,
            staged: None,
            table_estimate: estimate,
            exact_count: None,
            end_row: None,
            last_elapsed: None,
            error: None,
            visible: 0..0,
            anchor: None,
            focus: None,
            widths,
            requests_issued: 0,
            #[cfg(test)]
            offset_fetches: 0,
            edit: EditBuffer::default(),
            links: links::Links::default(),
            action: None,
            action_pinned: false,
        };
        this.recompute_shown();
        this
    }

    /// Columns the layout arranges (system-hidden ones only when shown), as positions in `meta`.
    fn layout_candidates(&self) -> Vec<usize> {
        self.meta
            .iter()
            .enumerate()
            .filter(|(_, c)| self.show_hidden || !c.hidden)
            .map(|(i, _)| i)
            .collect()
    }

    fn recompute_shown(&mut self) {
        let candidates = self.layout_candidates();
        let names: Vec<&str> = candidates
            .iter()
            .map(|i| self.meta[*i].name.as_str())
            .collect();
        self.shown = self
            .layout
            .arrange(&names)
            .into_iter()
            .map(|i| candidates[i])
            .collect();
        self.classes = self
            .shown
            .iter()
            .map(|i| classify(&self.meta[*i].type_name))
            .collect();
        self.recompute_formats();
    }

    fn recompute_formats(&mut self) {
        self.formats = self
            .shown
            .iter()
            .map(|i| self.layout.format(&self.meta[*i].name).cloned())
            .collect();
    }

    /// Change the layout. A different column set reloads the rows (`true`: the caller refreshes
    /// the table); a new order or format re-arranges the loaded rows in place.
    pub fn set_layout(&mut self, layout: ColumnLayout, cx: &mut Context<TableState<Self>>) {
        let old = self.headers();
        self.layout = layout;
        self.recompute_shown();
        let new = self.headers();
        let mut same_set = old.clone();
        same_set.sort();
        let mut new_set = new.clone();
        new_set.sort();
        if old != new {
            self.anchor = None;
            self.focus = None;
        }
        self.rearrange_pages(&old);
        if same_set != new_set {
            self.refresh(cx);
        }
        self.refresh_find();
        cx.notify();
    }

    /// The header tooltip: name and type, key and NOT NULL, and the column's comment.
    fn header_tooltip(&self, col: usize) -> SharedString {
        let Some(m) = self.column_meta(col) else {
            return SharedString::default();
        };
        let mut lines = vec![format!("{} {}", m.name, m.type_name)];
        let mut flags = Vec::new();
        if m.pk_position.is_some() {
            flags.push(t!("grid-header-primary-key"));
        }
        if m.not_null {
            flags.push("NOT NULL".to_owned());
        }
        if !flags.is_empty() {
            lines.push(flags.join(", "));
        }
        if let Some((_, expression)) = self.computed.iter().find(|(n, _)| *n == m.name) {
            lines.push(format!("= {expression}"));
        }
        if let Some(c) = self.col_def(col).and_then(|d| d.comment.as_deref()) {
            lines.push(c.to_owned());
        }
        lines.join("\n").into()
    }

    /// Put every loaded page's columns in the current order (they were in `old` order) and rebuild
    /// the display cells (formats may have changed). A page without a newly shown column is
    /// dropped until the reload brings it back: its rows must never be read with the wrong
    /// columns (row keys are read by position).
    fn rearrange_pages(&mut self, old: &[String]) {
        let new = self.headers();
        // A hidden identity column now rides along after the shown ones, as `make_request` asks.
        let identity = self.extra_identity_columns();
        let pages = std::mem::take(&mut self.pages);
        for (n, page) in pages {
            let from: Vec<String> = page.raw.columns.iter().map(|c| c.name.clone()).collect();
            let mut to = new.clone();
            for c in identity
                .iter()
                .chain(from.iter().filter(|n| !old.contains(n)))
            {
                if !to.contains(c) {
                    to.push(c.clone());
                }
            }
            let Some(raw) = reorder(&page.raw, &from, &to) else {
                continue;
            };
            let cells = raw
                .rows
                .iter()
                .map(|r| build_cells(r, &self.classes, &self.formats))
                .collect();
            self.pages.insert(
                n,
                Page {
                    cells,
                    raw: Arc::new(raw),
                },
            );
        }
    }

    /// Every column the layout arranges, in display order, with whether the user hid it.
    pub fn layout_columns(&self) -> Vec<(String, bool)> {
        let names: Vec<String> = self
            .layout_candidates()
            .into_iter()
            .map(|i| self.meta[i].name.clone())
            .collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        self.layout
            .ordered(&refs)
            .into_iter()
            .map(|i| (names[i].clone(), self.layout.hidden.contains(&names[i])))
            .collect()
    }

    /// The display format of shown column `col`.
    pub fn column_format(&self, col: usize) -> Option<&ColumnFormat> {
        self.formats.get(col).and_then(Option::as_ref)
    }

    // ---- find ---------------------------------------------------------------------------------

    /// Search the loaded rows for `term` (empty: stop searching).
    pub fn set_find(&mut self, term: &str) {
        self.find = Needle::new(term).map(|needle| Find {
            needle,
            matches: Vec::new(),
        });
        self.refresh_find();
    }

    /// Recompute the matches (rows arrived, values were edited, columns moved).
    pub fn refresh_find(&mut self) {
        let Some(needle) = self.find.as_ref().map(|f| f.needle.clone()) else {
            return;
        };
        let n = self.n_new();
        let mut rows: Vec<usize> = (0..n).collect();
        for (p, page) in &self.pages {
            rows.extend((0..page.cells.len()).map(|i| n + p * self.page_size + i));
        }
        let mut matches = Vec::new();
        for r in rows {
            for c in 0..self.shown.len() {
                if let Some(v) = self.raw_value(r, c)
                    && needle.matches(v.as_deref())
                {
                    matches.push((r, c));
                }
            }
        }
        if let Some(f) = self.find.as_mut() {
            f.matches = matches;
        }
    }

    fn is_match(&self, row: usize, col: usize) -> bool {
        self.find
            .as_ref()
            .is_some_and(|f| f.matches.binary_search(&(row, col)).is_ok())
    }

    /// True once the server has said there are no rows (and no new row is being typed).
    pub fn known_empty(&self) -> bool {
        self.end_row == Some(0) && self.n_new() == 0
    }

    /// Names of the table's own columns the grid shows, in order (what an export of this view
    /// contains and what a search looks in).
    pub fn export_columns(&self) -> Vec<String> {
        let mut names = self.headers();
        names.retain(|n| !self.is_virtual(n));
        names
    }

    pub fn shown_len(&self) -> usize {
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

    /// Display rows on screen; the pinned new rows count when the top is in view.
    pub fn rows_on_screen(&self) -> Range<usize> {
        let n = self.n_new();
        let start = if self.visible.start == 0 {
            0
        } else {
            self.visible.start + n
        };
        start..self.visible.end + n
    }

    /// The parser for shown column `col`'s values (Phase 12b).
    pub fn column_category(&self, col: usize) -> saveslot_core::value::TypeCategory {
        use saveslot_core::value::{Scalar, TypeCategory};
        self.column_meta(col)
            .map_or(TypeCategory::Scalar(Scalar::Other), |m| {
                let meta = saveslot_core::ColumnMeta {
                    name: m.name.clone(),
                    type_oid: m.type_oid,
                    type_name: Some(m.type_name.clone()),
                    origin: None,
                };
                TypeCategory::of_column(dialect_for(self.engine()), &meta)
            })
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

    pub fn is_loading(&self) -> bool {
        !self.loading.is_empty() || self.staged.is_some()
    }

    // ---- requests ----------------------------------------------------------------------------

    fn make_request(
        &self,
        filter: &Option<String>,
        value_filters: &[ValueFilter],
        order: &[(String, Dir)],
        page: usize,
    ) -> Planned {
        let keys = key_order(dialect_for(self.session.info().engine), order, &self.meta);
        // Hidden identity columns (CockroachDB `rowid`) ride along so rows can be keyed for editing;
        // key columns that are not shown ride along after them so page boundaries can be read.
        let mut columns = self.headers();
        columns.extend(self.extra_identity_columns());
        for k in keys.iter().flatten() {
            if !columns.contains(&k.name) {
                columns.push(k.name.clone());
            }
        }
        let req = PageRequest {
            table: self.table.clone(),
            computed: self
                .computed
                .iter()
                .filter(|(name, _)| columns.contains(name))
                .cloned()
                .collect(),
            columns,
            // With a key, OFFSET pages use the same total order as keyset pages, so the two agree.
            order: keys.as_deref().map_or_else(|| order.to_vec(), key_sort),
            default_order: primary_key(&self.meta)
                .iter()
                .map(|c| c.name.clone())
                .collect(),
            filter: filter.clone(),
            value_filters: value_filters.to_vec(),
            limit: self.page_size as u32,
            offset: (page * self.page_size) as u64,
        };
        Planned { req, keys }
    }

    /// How to fetch `page` (ADR-035): after the previous page's last key, before the next page's
    /// first key, the reversed query for a last page whose size is known, or OFFSET (page 0 and far
    /// jumps) when no neighbouring boundary is known.
    fn seek_for(&self, page: usize) -> Option<Seek> {
        if page == 0 {
            return None;
        }
        if let Some(b) = self.bounds.get(&(page - 1)) {
            return Some(Seek::After(b.last.clone()));
        }
        if let Some(b) = self.bounds.get(&(page + 1)) {
            return Some(Seek::Before(b.first.clone()));
        }
        let end = self.end_row?;
        (end > page * self.page_size && (end - 1) / self.page_size == page).then_some(Seek::End)
    }

    fn approximate(&self, page: usize) -> bool {
        self.bounds.get(&page).is_some_and(|b| b.approximate)
    }

    /// Make `tag` the action of the next fetches: the first pages of an opened table.
    pub fn begin_action(&mut self, tag: ActionTag) {
        self.action = Some((tag, Instant::now()));
    }

    /// `schema.table`, as action names show it.
    fn action_target(&self) -> String {
        format!("{}.{}", self.table.schema, self.table.name)
    }

    /// The action a fetch starting now belongs to: the current one while its fetches are in
    /// flight or the last landed under [`SCROLL_GAP`] ago, else a new scroll.
    fn fetch_action(&mut self) -> ActionTag {
        let now = Instant::now();
        if let Some((tag, last)) = &mut self.action
            && (!self.loading.is_empty() || now.duration_since(*last) < SCROLL_GAP)
        {
            *last = now;
            return tag.clone();
        }
        let tag = ActionTag::new(t!("action-scroll", target = self.action_target()));
        self.action = Some((tag.clone(), now));
        tag
    }

    fn spawn_fetch(
        &mut self,
        page: usize,
        planned: Planned,
        seek: Option<Seek>,
        generation: u64,
        cx: &mut Context<TableState<Self>>,
    ) -> Task<()> {
        self.requests_issued += 1;
        #[cfg(test)]
        if seek.is_none() && page > 0 {
            self.offset_fetches += 1;
        }
        let tag = self.fetch_action();
        let first = page * self.page_size;
        let rows = match (&seek, self.end_row) {
            (Some(Seek::End), None) => t!("step-last-rows"),
            (Some(Seek::End), Some(end)) => t!(
                "step-rows",
                from = saveslot_core::paging::group_digits(first as i64 + 1),
                to = saveslot_core::paging::group_digits(end as i64)
            ),
            _ => t!(
                "step-rows",
                from = saveslot_core::paging::group_digits(first as i64 + 1),
                to = saveslot_core::paging::group_digits((first + self.page_size) as i64)
            ),
        };
        let session = self.session.in_action(&tag).step(rows);
        let meta = self.meta.clone();
        let Planned { mut req, keys } = planned;
        // Page 0 and the end are anchored; a seek inherits its neighbour's anchoring; any other
        // OFFSET read is a far-jump landing.
        let approximate = match &seek {
            None => page > 0,
            Some(Seek::End) => false,
            Some(Seek::After(_)) => self.approximate(page - 1),
            Some(Seek::Before(_)) => self.approximate(page + 1),
        };
        if seek == Some(Seek::End)
            && let Some(end) = self.end_row
        {
            // The last page holds what is left after the full pages before it.
            req.limit = (end - page * self.page_size) as u32;
        }
        cx.spawn(async move |this, cx| {
            let res = match (&keys, &seek) {
                (Some(k), Some(s)) => session.fetch_keyset_page(&req, k, s, &meta).await,
                _ => session.fetch_page(&req, &meta).await,
            };
            let fetched = Fetched {
                page,
                columns: req.columns,
                keys,
                reversed: seek.as_ref().is_some_and(Seek::is_reversed),
                approximate,
            };
            this.update(cx, |t, cx| {
                t.delegate_mut().on_page(generation, fetched, res, cx)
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
        let planned = self.make_request(
            &self.filter.clone(),
            &self.value_filters.clone(),
            &self.order.clone(),
            page,
        );
        let seek = planned.keys.as_ref().and_then(|_| self.seek_for(page));
        // Without a boundary, only a page on screen lands by OFFSET. A prefetch page, or one whose
        // neighbour is still in flight, waits for that neighbour's boundary (`on_page` calls
        // `ensure_pages` again), so a far jump costs one OFFSET read.
        let on_screen = page * self.page_size < self.visible.end.max(1)
            && (page + 1) * self.page_size > self.visible.start;
        if planned.keys.is_some()
            && seek.is_none()
            && page > 0
            && (!on_screen
                || self.loading.contains_key(&(page - 1))
                || self.loading.contains_key(&(page + 1)))
        {
            return;
        }
        let task = self.spawn_fetch(page, planned, seek, self.generation, cx);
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
        fetched: Fetched,
        res: Result<(Arc<ResultSet>, Duration), CoreError>,
        cx: &mut Context<TableState<Self>>,
    ) {
        let page = fetched.page;
        // A response for a request that was superseded (sort/filter change, cancel) is ignored,
        // and does not extend the current action's scroll window either.
        let staged_match = self
            .staged
            .as_ref()
            .is_some_and(|s| s.generation == generation);
        if generation != self.generation && !staged_match {
            return;
        }
        if let Some((_, last)) = &mut self.action {
            *last = Instant::now();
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
                    self.value_filters = st.value_filters;
                    self.order = st.order;
                    self.pages.clear();
                    self.bounds.clear();
                    self.loading.clear();
                    self.end_row = None;
                    self.exact_count = None;
                } else {
                    self.loading.remove(&page);
                }
                let len = rs.rows.len();
                // A short page read forwards is the end; a backward read is sized to fit, or short
                // because rows went away, and says nothing about the end.
                if len < self.page_size && !fetched.reversed {
                    self.end_row = Some(page * self.page_size + len);
                }
                if let Some(keys) = &fetched.keys {
                    let key = |row: Option<&Vec<saveslot_core::Cell>>| {
                        row.and_then(|r| key_values(keys, &fetched.columns, r))
                    };
                    if let (Some(first), Some(last)) = (key(rs.rows.first()), key(rs.rows.last())) {
                        self.bounds.insert(
                            page,
                            PageBounds {
                                first,
                                last,
                                approximate: fetched.approximate,
                            },
                        );
                    }
                }
                // Columns moved while this page was on its way: put it in the current order.
                let shown = self.headers();
                let rs = if fetched.columns.starts_with(&shown) {
                    rs
                } else {
                    let extra = fetched.columns.iter().filter(|n| !shown.contains(n));
                    let to: Vec<String> = shown.iter().cloned().chain(extra.cloned()).collect();
                    match reorder(&rs, &fetched.columns, &to) {
                        Some(r) => Arc::new(r),
                        None => {
                            cx.notify();
                            return;
                        }
                    }
                };
                let cells = rs
                    .rows
                    .iter()
                    .map(|r| build_cells(r, &self.classes, &self.formats))
                    .collect();
                self.pages.insert(page, Page { cells, raw: rs });
                self.refresh_find();
                self.last_elapsed = Some(elapsed);
                crate::perf::record("page_fetch", elapsed);
                self.error = None;
                cx.notify();
                self.ensure_pages(cx);
            }
            Err(e) => {
                if staged_match {
                    self.staged = None;
                }
                self.loading.remove(&page);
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
        self.reload_with(filter, self.value_filters.clone(), order, cx);
    }

    /// Replace the filter-by-value conditions; like a filter change, the old rows and conditions
    /// stay until the new first page arrives.
    pub fn set_value_filters(
        &mut self,
        value_filters: Vec<ValueFilter>,
        cx: &mut Context<TableState<Self>>,
    ) {
        self.reload_with(self.filter.clone(), value_filters, self.order.clone(), cx);
    }

    fn reload_with(
        &mut self,
        filter: Option<String>,
        value_filters: Vec<ValueFilter>,
        order: Vec<(String, Dir)>,
        cx: &mut Context<TableState<Self>>,
    ) {
        // Whatever asked for it (a header, a saved view), a virtual column is never a sort key.
        let mut order = order;
        order.retain(|(name, _)| !self.is_virtual(name));
        if !std::mem::take(&mut self.action_pinned) {
            let target = self.action_target();
            let name = if filter != self.filter || value_filters != self.value_filters {
                t!("action-filter", target = target)
            } else if order != self.order {
                t!("action-sort", target = target)
            } else {
                t!("action-refresh", target = target)
            };
            self.action = Some((ActionTag::new(name), Instant::now()));
        }
        self.generation += 1;
        let generation = self.generation;
        // Everything in flight belongs to the old request: drop it.
        self.loading.clear();
        self.error = None;
        let planned = self.make_request(&filter, &value_filters, &order, 0);
        self.staged = Some(Staged {
            generation,
            filter,
            value_filters,
            order,
        });
        let task = self.spawn_fetch(0, planned, None, generation, cx);
        self.loading.insert(0, task);
        cx.notify();
    }

    pub fn refresh(&mut self, cx: &mut Context<TableState<Self>>) {
        self.reload(self.filter.clone(), self.order.clone(), cx);
    }

    /// [`refresh`](Self::refresh) as a step of `tag` (the re-read after applying changes).
    pub fn refresh_in(&mut self, tag: ActionTag, cx: &mut Context<TableState<Self>>) {
        self.action = Some((tag, Instant::now()));
        self.action_pinned = true;
        self.refresh(cx);
    }

    /// Drop in-flight loads and cancel the server-side statement.
    pub fn cancel(&mut self, cx: &mut Context<TableState<Self>>) {
        if !self.is_loading() {
            return;
        }
        self.generation += 1;
        self.staged = None;
        self.loading.clear();
        self.session
            .cancel_in_background(&self.runtime, std::time::Duration::from_secs(15));
        cx.notify();
    }

    pub fn set_show_hidden(&mut self, show: bool, cx: &mut Context<TableState<Self>>) {
        if self.show_hidden == show {
            return;
        }
        let old = self.headers();
        self.show_hidden = show;
        self.recompute_shown();
        self.anchor = None;
        self.focus = None;
        self.rearrange_pages(&old);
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

    /// One past the last loaded row.
    pub fn loaded_end(&self) -> usize {
        self.pages
            .iter()
            .map(|(p, pg)| p * self.page_size + pg.cells.len())
            .max()
            .unwrap_or(0)
    }

    /// The row estimate, unless a filter is on: the table-wide one says nothing about its result.
    fn estimate(&self) -> Option<i64> {
        self.table_estimate
            .filter(|_| self.filter.is_none() && self.value_filters.is_empty())
    }

    pub(super) fn total_rows(&self) -> usize {
        if let Some(e) = self.end_row {
            return e;
        }
        let lower = self.loaded_end();
        match self.estimate() {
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

    /// The session's engine, for the statements built from this grid (export, count).
    pub fn engine(&self) -> saveslot_core::EngineKind {
        self.session.info().engine
    }

    /// The connection the grid reads through.
    pub fn session(&self) -> SessionHandle {
        self.session.clone()
    }

    pub fn status(&self) -> StatusInfo {
        let end = self.end_row;
        let total = match (self.exact_count, end, self.estimate()) {
            (Some(n), _, _) => TotalRows::Exact(usize::try_from(n).unwrap_or(0)),
            (None, Some(n), _) => TotalRows::Exact(n),
            (None, None, Some(e)) => TotalRows::Estimate(usize::try_from(e).unwrap_or(0)),
            _ => TotalRows::Unknown,
        };
        let loaded = self.pages.values().map(|p| p.cells.len()).sum();
        // A page asks for `page_size` rows; once the end is known, the last one asks for the rest.
        let fetching = self
            .loading
            .keys()
            .map(|p| match end {
                Some(e) => e.saturating_sub(p * self.page_size).min(self.page_size),
                None => self.page_size,
            })
            .sum();
        let showing = if self.visible.is_empty() {
            None
        } else {
            Some(self.visible.start..self.visible.end.min(self.total_rows()))
        };
        StatusInfo {
            total,
            loaded,
            fetching,
            showing,
            elapsed: self.last_elapsed,
            approximate_position: !self.visible.is_empty()
                && self.approximate(self.visible.start / self.page_size),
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
    /// A filter-by-value condition from the selection (ADR-037): the focused cell's column and
    /// value, or for `In` the distinct values of that column in the selected rows. A NULL cell turns
    /// `=`/`<>` into `IS NULL`/`IS NOT NULL`; `None` when the operator cannot apply (an ordering or
    /// prefix test against NULL, a row that is not loaded).
    pub fn value_filter_from_selection(&self, op: ValueOp) -> Option<ValueFilter> {
        let (row, col) = self.focus.or(self.anchor)?;
        let meta = self.column_meta(col)?;
        // A filter runs on the table, which has no such column.
        if self.is_virtual(&meta.name) {
            return None;
        }
        let (op, values) = match op {
            ValueOp::IsNull | ValueOp::IsNotNull => (op, vec![]),
            ValueOp::In => {
                let range = self.range()?;
                let mut values: Vec<String> = Vec::new();
                for r in range.rows.0..=range.rows.1 {
                    if let Some(v) = self.raw_value(r, col)?
                        && !values.contains(&v)
                    {
                        values.push(v);
                    }
                }
                if values.is_empty() {
                    return None;
                }
                (op, values)
            }
            _ => match (op, self.raw_value(row, col)?) {
                (_, Some(v)) => (op, vec![v]),
                (ValueOp::Eq, None) => (ValueOp::IsNull, vec![]),
                (ValueOp::NotEq, None) => (ValueOp::IsNotNull, vec![]),
                _ => return None,
            },
        };
        Some(ValueFilter {
            column: meta.name.clone(),
            type_name: meta.type_name.clone(),
            op,
            values,
        })
    }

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
        .tooltip(with_keys(
            t!("data-open-cell-editor"),
            "OpenCellEditor",
            Area::DataGrid,
            cx,
        ))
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
        // Sorting runs on the table, which has no virtual column.
        if self.is_virtual(&m.name) {
            c.sort = None;
        }
        // At least one column keeps scrolling.
        if ix < self.layout.frozen.min(self.shown.len().saturating_sub(1)) {
            c = c.fixed_left();
        }
        if self.column_class(ix).right_aligned() {
            c = c.text_right();
        }
        c
    }

    fn move_column(
        &mut self,
        col_ix: usize,
        to_ix: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) {
        let old = self.headers();
        let names: Vec<String> = self
            .layout_candidates()
            .into_iter()
            .map(|i| self.meta[i].name.clone())
            .collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        self.layout.move_column(&names, col_ix, to_ix);
        self.recompute_shown();
        self.anchor = None;
        self.focus = None;
        self.rearrange_pages(&old);
        self.refresh_find();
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
        if self.is_virtual(&name) {
            return;
        }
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
                    .ok_variant(gpui_kit::component::button::ButtonVariant::Danger)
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
        let mut h = h_flex()
            .id(SharedString::from(format!("th-{}", m.name)))
            .gap_1()
            .w_full()
            .overflow_hidden();
        if m.pk_position.is_some() {
            h = h.child(Icon::new(IconName::KeyRound).size_3().text_color(muted));
        }
        let tip = self.header_tooltip(col_ix);
        h.child(Label::new(m.name.clone()))
            .child(
                Label::new(m.type_name.clone())
                    .text_color(muted)
                    .text_size(px(10.)),
            )
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
            })
    }

    fn render_header(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        let width = row_number_width(self.total_rows() + self.n_new());
        gpui_kit::div()
            .id("header")
            .child(render_row_number_head(width, cx))
    }

    fn render_tr(
        &mut self,
        row_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        let n = self.n_new();
        let rows = self.total_rows() + n;
        let number = if row_ix >= rows {
            RowNumber::Blank
        } else if row_ix < n {
            RowNumber::New
        } else {
            // Paged rows start after the pinned new rows.
            RowNumber::Nth(row_ix - n + 1)
        };
        let selected = self
            .range()
            .is_some_and(|r| r.row_range().contains(&row_ix));
        let cell = render_row_number(number, selected, row_number_width(rows), cx).when(
            row_ix < rows,
            |cell| {
                // A click selects the whole row; with Shift, every row from the anchor to it.
                cell.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |t, ev: &MouseDownEvent, window, cx| {
                        let last = t.delegate().columns_count(cx).saturating_sub(1);
                        let d = t.delegate_mut();
                        if !ev.modifiers.shift {
                            d.select_cell(row_ix, 0, false);
                        }
                        d.select_cell(row_ix, last, true);
                        window.focus(&t.focus_handle(cx), cx);
                        cx.notify();
                    }),
                )
            },
        );
        gpui_kit::div().id(("row", row_ix)).child(cell)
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
            (None, Some(v)) => match self.render_link(row_ix, col_ix, &v.cell, cx) {
                Some(link) => render_link_cell(&v.cell, &v.state, in_range, link, cx),
                None => render_cell(&v.cell, &v.state, in_range, cx),
            },
            (None, None) => render_placeholder(row_ix, cx),
        };
        let mut outer = gpui_kit::div().size_full();
        if self.is_match(row_ix, col_ix) {
            outer = outer.border_1().border_color(cx.theme().warning);
        }
        // Shift+click and drag extend the range; a plain click starts a new one.
        outer
            .child(inner)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |t, ev: &gpui_kit::MouseDownEvent, _, cx| {
                    t.delegate_mut()
                        .select_cell(row_ix, col_ix, ev.modifiers.shift);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |t, ev: &gpui_kit::MouseMoveEvent, _, cx| {
                let d = t.delegate();
                if ev.pressed_button == Some(MouseButton::Left)
                    && d.anchor.is_some()
                    && d.focus != Some((row_ix, col_ix))
                {
                    t.delegate_mut().select_cell(row_ix, col_ix, true);
                    cx.notify();
                }
            }))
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
        cx: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        let mut m = menu
            .menu("Copy", Box::new(CopySelection))
            .menu("Copy with headers", Box::new(CopyWithHeaders))
            .menu("Copy as CSV", Box::new(CopyAsCsv))
            .menu("Copy as JSON", Box::new(CopyAsJson))
            .menu("Copy as JSON lines", Box::new(CopyAsJsonLines))
            .menu("Copy as XML", Box::new(CopyAsXml))
            .menu("Copy as HTML table", Box::new(CopyAsHtml))
            .menu("Copy as Markdown", Box::new(CopyAsMarkdown))
            .menu("Copy as SQL IN (…)", Box::new(CopyAsSqlIn))
            .menu("Copy as SQL INSERT", Box::new(CopyAsSqlInsert))
            .menu("Copy as SQL UPDATE", Box::new(CopyAsSqlUpdate))
            .menu("Copy as SQL upsert", Box::new(CopyAsSqlUpsert))
            .menu("Copy as SQL WHERE", Box::new(CopyAsSqlWhere));
        for t in crate::extractors::Extractors::usable(cx) {
            let label = format!("Copy with template: {}", t.name());
            m = m.menu(
                label,
                Box::new(CopyAsTemplate {
                    name: t.name().to_owned(),
                }),
            );
        }
        let mut m = m
            .menu("Edit templates…", Box::new(EditTemplates))
            .menu("Inspect cell", Box::new(InspectCell));
        m = m.separator();
        let on_virtual = self
            .focus
            .or(self.anchor)
            .is_some_and(|(_, c)| self.is_virtual_col(c));
        if !on_virtual {
            m = m
                .menu("Filter: equal to this value", Box::new(FilterEqual))
                .menu("Filter: not equal to this value", Box::new(FilterNotEqual))
                .menu("Filter: less than this value", Box::new(FilterLess))
                .menu("Filter: greater than this value", Box::new(FilterGreater))
                .menu("Filter: starts with this value", Box::new(FilterStartsWith))
                .menu("Filter: is NULL", Box::new(FilterIsNull))
                .menu("Filter: is not NULL", Box::new(FilterIsNotNull))
                .menu(
                    "Filter: any of the selected values",
                    Box::new(FilterInSelection),
                )
                .menu("Quick filter on this column…", Box::new(FilterColumn));
        }
        if let Some(d) = self.description() {
            let focused = self
                .focus
                .or(self.anchor)
                .and_then(|(_, c)| self.column_name(c));
            if focused.is_some_and(|c| d.is_fk_column(c)) {
                m = m.menu("Go to referenced row", Box::new(GoToReferencedRow));
            }
            if !d.referenced_by.is_empty() {
                m = m.menu("Show referencing rows…", Box::new(ShowReferencingRows));
            }
        }
        if !self.value_filters.is_empty() {
            m = m.menu("Clear value filters", Box::new(ClearValueFilters));
        }
        m = m.separator();
        if self.is_editable() {
            m = m
                .menu("Edit cell", Box::new(EditCell))
                .menu("Set value…", Box::new(SetSelectionValue))
                .menu("Set NULL", Box::new(SetNull))
                .menu("Set DEFAULT (new rows)", Box::new(SetDefault))
                .menu("Fill down", Box::new(FillDown))
                .menu("Paste", Box::new(PasteCells))
                .menu("Paste as new rows", Box::new(PasteAsNewRows))
                .menu("Revert cell", Box::new(RevertCell))
                .menu("Revert row", Box::new(RevertRow))
                .menu("Delete row", Box::new(DeleteRow))
                .menu("Insert row", Box::new(InsertRow))
                .menu("Clone row", Box::new(CloneRow));
        }
        m = m
            .separator()
            .menu("Format column…", Box::new(FormatColumn))
            .menu("Hide column", Box::new(HideColumn))
            .menu("Freeze columns up to here", Box::new(FreezeColumns));
        if self.layout.frozen > 0 {
            m = m.menu("Unfreeze columns", Box::new(UnfreezeColumns));
        }
        m = m
            .menu("Columns…", Box::new(ChooseColumns))
            .menu("Find…", Box::new(FindInGrid));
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
