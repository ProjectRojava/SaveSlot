//! `ResultSetDelegate`: a grid over one in-memory result set, sorted and filtered client-side with
//! typed values in the session's engine order (Phase 12d). Used by query results; unit-tested here.
//! An editable result (Phase 12j) also carries pending changes, in `editing`.

mod editing;

pub use editing::ResultEditing;

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::Focusable as _;
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::table::{Column, ColumnSort, TableDelegate, TableState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Context, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, ParentElement as _, Styled as _, Window, div, px,
};
use saveslot_core::value::{TypeCategory, compare_cells};
use saveslot_core::{Dialect, EngineKind, ResultSet, TypeClass, ValueFilter, ValueOp, classify};

use crate::actions::*;

use super::cell::{
    GridCell, RowNumber, build_cells, render_cell, render_row_number, render_row_number_head,
    row_number_width,
};
use super::selection::Selection;

/// More than any window shows at once.
const READY_ROWS: usize = 500;

pub struct ResultSetDelegate {
    rs: Arc<ResultSet>,
    engine: EngineKind,
    classes: Vec<TypeClass>,
    categories: Vec<TypeCategory>,
    /// The rows shown lately, ready to draw, by their index in `rs.rows`. Not all of them: a
    /// second copy of every value more than doubles what a large result takes.
    ready: HashMap<usize, Vec<GridCell>>,
    /// Display order: indices into `rs.rows` that pass `filters`, sorted.
    order: Vec<usize>,
    sort: Option<(usize, ColumnSort)>,
    /// Filter-by-value conditions evaluated locally, with the column index they apply to.
    filters: Vec<(usize, ValueFilter)>,
    /// The selected range, in display positions; cleared when the order changes.
    selection: Selection,
    /// Set when the result can be edited (Phase 12j).
    edit: Option<ResultEditing>,
    /// The menu of a cell only copies: where the result is shown has no filters and no inspector.
    copy_only: bool,
}

impl ResultSetDelegate {
    /// `dialect` is the session's: local order follows its engine where engines differ.
    pub fn new(rs: Arc<ResultSet>, dialect: &dyn Dialect) -> Self {
        let engine = dialect.engine();
        let classes: Vec<TypeClass> = rs
            .columns
            .iter()
            .map(|c| c.type_name.as_deref().map_or(TypeClass::Text, classify))
            .collect();
        let categories = rs
            .columns
            .iter()
            .map(|c| TypeCategory::of_column(dialect, c))
            .collect();
        let order = (0..rs.rows.len()).collect();
        Self {
            rs,
            engine,
            classes,
            categories,
            ready: HashMap::new(),
            order,
            sort: None,
            filters: Vec::new(),
            selection: Selection::default(),
            edit: None,
            copy_only: false,
        }
    }

    /// The cell at a display position, ready to draw. A row is made ready once, not on every
    /// frame: one JSON value can be megabytes long.
    fn shown_cell(&mut self, row: usize, col: usize) -> Option<GridCell> {
        let src = *self.order.get(row)?;
        let values = self.rs.rows.get(src)?;
        if self.ready.len() >= READY_ROWS && !self.ready.contains_key(&src) {
            self.ready.clear();
        }
        self.ready
            .entry(src)
            .or_insert_with(|| build_cells(values, &self.classes, &[]))
            .get(col)
            .cloned()
    }

    pub fn copy_only(self) -> Self {
        Self {
            copy_only: true,
            ..self
        }
    }

    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    pub fn select_cell(&mut self, row: usize, col: usize, extend: bool) {
        self.selection.select(row, col, extend);
    }

    /// Shift+arrow: move the focus corner; returns it for scrolling.
    pub fn extend_selection(&mut self, delta: (isize, isize)) -> Option<(usize, usize)> {
        let (rows, cols) = (self.order.len(), self.rs.columns.len());
        self.selection.extend(delta, rows, cols)
    }

    /// The selected range's cells for the aggregate panel; none for a single cell.
    pub fn selected_cells(&self) -> super::PanelInput {
        let Some(range) = self.selection.range().filter(|r| r.cell_count() > 1) else {
            return super::PanelInput::None;
        };
        // The focus can sit past the last row (a drag below the grid); count the rows there are.
        let last = self.order.len().saturating_sub(1);
        super::PanelInput::Cells(
            range
                .row_range()
                .filter(|r| *r <= last)
                .flat_map(|r| {
                    range
                        .col_range()
                        .map(move |c| (self.category(c), self.raw(r, c).flatten()))
                })
                .collect(),
        )
    }

    /// The rows the other views show: the selected rows when the range spans several, otherwise
    /// every row, in display order.
    pub fn view_rows(&self) -> super::ViewRows {
        let n = self.order.len();
        let rows = match self.selection.range().filter(|r| r.row_range().count() > 1) {
            Some(r) => *r.row_range().start()..(r.row_range().end() + 1).min(n),
            None => 0..n,
        };
        let cols = self.rs.columns.len();
        let focus = self.selection.focus().map_or(0, |(r, _)| r);
        super::ViewRows {
            headers: self.rs.columns.iter().map(|c| c.name.clone()).collect(),
            types: self
                .rs
                .columns
                .iter()
                .map(|c| c.type_name.clone().unwrap_or_default())
                .collect(),
            comments: vec![None; cols],
            categories: (0..cols).map(|c| self.category(c)).collect(),
            right_aligned: (0..cols).map(|c| self.class(c).right_aligned()).collect(),
            current: focus.saturating_sub(rows.start),
            first_row: rows.start,
            rows: rows
                .map(|r| (0..cols).map(|c| self.raw(r, c).flatten()).collect())
                .collect(),
        }
    }

    /// Result rows (indices into the result set) of the selected range, or of the focused cell,
    /// at most `limit` of them; for views that follow the grid's selection (Phase 12m).
    pub fn selected_rows(&self, limit: usize) -> Vec<usize> {
        let rows = match (self.selection.range(), self.selection.focus()) {
            (Some(r), _) => r.row_range(),
            (None, Some((f, _))) => f..=f,
            (None, None) => return Vec::new(),
        };
        rows.filter_map(|d| self.order.get(d).copied())
            .take(limit)
            .collect()
    }

    /// Select result row `row` (an index into the result set) in the grid, keeping the selected
    /// column; returns its display position, or `None` when it is filtered out.
    pub fn select_row(&mut self, row: usize) -> Option<usize> {
        let display = self.order.iter().position(|r| *r == row)?;
        let col = self.selection.focus().map_or(0, |(_, c)| c);
        self.selection.select(display, col, false);
        Some(display)
    }

    /// The session's engine, which says how its type names are read.
    pub fn engine(&self) -> EngineKind {
        self.engine
    }

    /// The parser for column `col`'s values.
    pub fn category(&self, col: usize) -> TypeCategory {
        self.categories
            .get(col)
            .copied()
            .unwrap_or(TypeCategory::Scalar(saveslot_core::value::Scalar::Other))
    }

    /// The local filter-by-value conditions, for the chips.
    pub fn value_filters(&self) -> impl Iterator<Item = &ValueFilter> {
        self.filters.iter().map(|(_, f)| f)
    }

    /// Add a condition from the cell at display position `(row, col)`; `false` when the operator
    /// cannot apply (an ordering or prefix test against NULL). A NULL cell turns `=`/`<>` into
    /// `IS NULL`/`IS NOT NULL`, as on tables.
    pub fn add_value_filter(&mut self, op: ValueOp, row: usize, col: usize) -> bool {
        let (Some(value), Some(meta)) = (self.raw(row, col), self.rs.columns.get(col)) else {
            return false;
        };
        let (op, values) = match (op, value) {
            (ValueOp::IsNull | ValueOp::IsNotNull, _) => (op, vec![]),
            (_, Some(v)) => (op, vec![v]),
            (ValueOp::Eq, None) => (ValueOp::IsNull, vec![]),
            (ValueOp::NotEq, None) => (ValueOp::IsNotNull, vec![]),
            _ => return false,
        };
        let f = ValueFilter {
            column: meta.name.clone(),
            type_name: meta.type_name.clone().unwrap_or_default(),
            op,
            values,
        };
        if !self.filters.iter().any(|(_, g)| *g == f) {
            self.filters.push((col, f));
            self.resort();
        }
        true
    }

    /// Add quick filter conditions on column `col` (display position), skipping ones already set.
    pub fn add_value_filters(&mut self, col: usize, filters: Vec<ValueFilter>) {
        for f in filters {
            if !self.filters.iter().any(|(_, g)| *g == f) {
                self.filters.push((col, f));
            }
        }
        self.resort();
    }

    pub fn remove_value_filter(&mut self, index: usize) {
        if index < self.filters.len() {
            self.filters.remove(index);
            self.resort();
        }
    }

    pub fn clear_value_filters(&mut self) {
        self.filters.clear();
        self.resort();
    }

    /// True when the result was capped (a "truncated" footer is shown).
    #[cfg(test)]
    pub fn truncated(&self) -> bool {
        self.rs.truncated
    }

    fn resort(&mut self) {
        // Display positions name other rows now.
        self.selection.clear();
        let (engine, rows) = (self.engine, &self.rs.rows);
        let cell = |r: usize, c: usize| rows.get(r).and_then(|row| row.get(c)?.as_str());
        let category = |c: usize| {
            self.categories
                .get(c)
                .copied()
                .unwrap_or(TypeCategory::Scalar(saveslot_core::value::Scalar::Other))
        };
        self.order = (0..rows.len())
            .filter(|r| {
                self.filters
                    .iter()
                    .all(|(c, f)| f.matches(engine, category(*c), cell(*r, *c)))
            })
            .collect();
        if let Some((col, dir)) = self.sort
            && dir != ColumnSort::Default
        {
            let cat = category(col);
            self.order.sort_by(|a, b| {
                let (x, y) = (cell(*a, col), cell(*b, col));
                let o = compare_cells(engine, cat, x, y);
                // Descending keeps NULLs last, like ascending.
                if dir == ColumnSort::Descending && x.is_some() && y.is_some() {
                    o.reverse()
                } else {
                    o
                }
            });
        }
    }

    /// Raw text of the cell at display position `(row, col)`; `None` outside the result.
    /// The rows as the server returned them (before any client-side sort).
    pub fn result_set(&self) -> &Arc<ResultSet> {
        &self.rs
    }

    /// The selected cells as tab-separated text; none for a single cell.
    pub fn range_text(&self) -> Option<String> {
        let range = self.selection.range().filter(|r| r.cell_count() > 1)?;
        // Rows past the end (the range was dragged below the grid) are left out.
        let first_col = *range.col_range().start();
        let rows: Vec<Vec<Option<String>>> = range
            .row_range()
            .filter(|r| self.raw(*r, first_col).is_some())
            .map(|r| {
                range
                    .col_range()
                    .map(|c| self.raw(r, c).flatten())
                    .collect()
            })
            .collect();
        Some(saveslot_core::format_tsv(None, &rows))
    }

    pub fn raw(&self, row: usize, col: usize) -> Option<Option<String>> {
        let src = *self.order.get(row)?;
        Some(self.rs.rows.get(src)?.get(col)?.as_str().map(str::to_owned))
    }

    pub fn column_meta(&self, col: usize) -> Option<&saveslot_core::ColumnMeta> {
        self.rs.columns.get(col)
    }

    pub fn class(&self, col: usize) -> TypeClass {
        self.classes.get(col).copied().unwrap_or(TypeClass::Text)
    }

    /// Row indices in display order (for tests).
    #[cfg(test)]
    pub fn display_order(&self) -> &[usize] {
        &self.order
    }
}

impl TableDelegate for ResultSetDelegate {
    fn columns_count(&self, _: &App) -> usize {
        self.rs.columns.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.order.len()
    }

    /// Nothing: the query tab draws "returned no rows" over the grid, and the table's built-in
    /// icon would sit on top of it.
    fn render_empty(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        gpui_kit::div()
    }

    fn context_menu(
        &mut self,
        _row: usize,
        menu: PopupMenu,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        let mut m = menu;
        if self.copy_only {
            return m.menu("Copy", Box::new(CopySelection));
        }
        if self.edit.is_some() {
            m = m
                .menu("Edit cell…", Box::new(EditCell))
                .menu("Set NULL", Box::new(SetNull))
                .menu("Revert", Box::new(RevertCell))
                .menu("Delete row / restore row", Box::new(DeleteRow))
                .separator();
        }
        m = m
            .menu("Copy", Box::new(CopySelection))
            .menu("Inspect cell", Box::new(InspectCell))
            .separator()
            .menu("Filter: equal to this value", Box::new(FilterEqual))
            .menu("Filter: not equal to this value", Box::new(FilterNotEqual))
            .menu("Filter: less than this value", Box::new(FilterLess))
            .menu("Filter: greater than this value", Box::new(FilterGreater))
            .menu("Filter: starts with this value", Box::new(FilterStartsWith))
            .menu("Filter: is NULL", Box::new(FilterIsNull))
            .menu("Filter: is not NULL", Box::new(FilterIsNotNull))
            .menu("Quick filter on this column…", Box::new(FilterColumn));
        if !self.filters.is_empty() {
            m = m.menu("Clear value filters", Box::new(ClearValueFilters));
        }
        m
    }

    fn column(&self, ix: usize, _: &App) -> Column {
        let m = &self.rs.columns[ix];
        let mut c = Column::new(m.name.clone(), m.name.clone())
            .width(px(160.))
            .sortable()
            .movable(true)
            .resizable(true);
        if self.classes[ix].right_aligned() {
            c = c.text_right();
        }
        c
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        self.sort = Some((col_ix, sort));
        self.resort();
        cx.notify();
    }

    fn render_header(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        let width = row_number_width(self.order.len());
        div().id("header").child(render_row_number_head(width, cx))
    }

    fn render_tr(
        &mut self,
        row_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        let rows = self.order.len();
        let number = if row_ix < rows {
            RowNumber::Nth(row_ix + 1)
        } else {
            RowNumber::Blank
        };
        let selected = self
            .selection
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
        div().id(("row", row_ix)).child(cell)
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        match self.shown_cell(row_ix, col_ix) {
            Some(base) => {
                let (c, state) = self.edited_cell(row_ix, col_ix, &base);
                let in_range = self
                    .selection
                    .range()
                    .is_some_and(|r| r.contains(row_ix, col_ix));
                // Click starts a range, Shift+click and drag extend it.
                div()
                    .size_full()
                    .child(render_cell(&c, &state, in_range, cx))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |t, ev: &MouseDownEvent, _, cx| {
                            t.delegate_mut()
                                .select_cell(row_ix, col_ix, ev.modifiers.shift);
                            cx.notify();
                        }),
                    )
                    .on_mouse_move(cx.listener(move |t, ev: &MouseMoveEvent, _, cx| {
                        let s = t.delegate().selection;
                        if ev.pressed_button == Some(MouseButton::Left)
                            && s.has_anchor()
                            && s.focus() != Some((row_ix, col_ix))
                        {
                            t.delegate_mut().select_cell(row_ix, col_ix, true);
                            cx.notify();
                        }
                    }))
                    .into_any_element()
            }
            None => div().into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use saveslot_core::{Cell, ColumnMeta};

    fn rs() -> Arc<ResultSet> {
        // Real OIDs: the typed order comes from the type OID, as in server results.
        let col = |n: &str, t: &str, oid: u32| ColumnMeta {
            name: n.into(),
            type_oid: oid,
            type_name: Some(t.into()),
            origin: None,
        };
        Arc::new(ResultSet {
            columns: vec![col("n", "integer", 23), col("s", "text", 25)],
            rows: vec![
                vec![Cell::text("10"), Cell::text("b")],
                vec![Cell::text("9"), Cell::Null],
                vec![Cell::Null, Cell::text("a")],
            ],
            truncated: true,
            command_tag: None,
        })
    }

    #[test]
    fn only_rows_that_were_shown_lately_are_kept_ready_to_draw() {
        let rows = 3 * READY_ROWS;
        let many = Arc::new(ResultSet {
            rows: (0..rows)
                .map(|n| vec![Cell::text(n.to_string()), Cell::Null])
                .collect(),
            ..ResultSet::clone(&rs())
        });
        let mut d = ResultSetDelegate::new(many, &saveslot_core::dialect::PostgresDialect);
        assert!(d.ready.is_empty());
        for row in 0..rows {
            let cell = d.shown_cell(row, 0).expect("the cell is there");
            assert_eq!(cell.text, row.to_string());
            assert!(d.shown_cell(row, 1).expect("the cell is there").is_null);
            assert!(d.ready.len() <= READY_ROWS);
        }
        assert!(d.shown_cell(rows, 0).is_none());
        assert!(d.shown_cell(0, 2).is_none());
        // In the order on screen.
        d.sort = Some((0, ColumnSort::Descending));
        d.resort();
        let first = d.shown_cell(0, 0).expect("the cell is there");
        assert_eq!(first.text, (rows - 1).to_string());
    }

    #[test]
    fn numeric_columns_sort_numerically_and_nulls_stay_last() {
        let mut d = ResultSetDelegate::new(rs(), &saveslot_core::dialect::PostgresDialect);
        d.sort = Some((0, ColumnSort::Ascending));
        d.resort();
        assert_eq!(d.display_order(), [1, 0, 2]);
        d.sort = Some((0, ColumnSort::Descending));
        d.resort();
        assert_eq!(d.display_order(), [0, 1, 2]);
        d.sort = Some((1, ColumnSort::Ascending));
        d.resort();
        assert_eq!(d.display_order(), [2, 0, 1]);
        d.sort = Some((1, ColumnSort::Default));
        d.resort();
        assert_eq!(d.display_order(), [0, 1, 2]);
        assert!(d.truncated());
    }

    #[test]
    fn value_filters_narrow_rows_locally_and_compose_with_the_sort() {
        let mut d = ResultSetDelegate::new(rs(), &saveslot_core::dialect::PostgresDialect);
        // Row 1 holds n = 9: keep n > 9.
        assert!(d.add_value_filter(ValueOp::Gt, 1, 0));
        assert_eq!(d.display_order(), [0]);
        d.clear_value_filters();
        // A NULL cell turns "equal" into IS NULL; "less than" NULL does not apply.
        assert!(d.add_value_filter(ValueOp::Eq, 1, 1));
        assert_eq!(
            d.value_filters()
                .map(ValueFilter::label)
                .collect::<Vec<_>>(),
            ["s is NULL"]
        );
        assert_eq!(d.display_order(), [1]);
        assert!(!d.add_value_filter(ValueOp::Lt, 0, 1));
        d.remove_value_filter(0);
        assert!(d.add_value_filter(ValueOp::IsNotNull, 0, 0));
        d.sort = Some((0, ColumnSort::Descending));
        d.resort();
        assert_eq!(d.display_order(), [0, 1]);
        assert_eq!(d.raw(1, 0), Some(Some("9".into())));
    }
}
