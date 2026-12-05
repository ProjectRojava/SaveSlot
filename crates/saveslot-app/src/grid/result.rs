//! `ResultSetDelegate`: a grid over one in-memory result set, sorted client-side.
//! Used by query results (Phase 4) and structure tables (Phase 5); unit-tested here.

use std::sync::Arc;

use gpui_kit::component::table::{Column, ColumnSort, TableDelegate, TableState};
use gpui_kit::{App, Context, IntoElement, Window, div, px};
use saveslot_core::{ResultSet, TypeClass, classify, compare_values};

use super::cell::{EditState, GridCell, build_cells, render_cell};

pub struct ResultSetDelegate {
    rs: Arc<ResultSet>,
    classes: Vec<TypeClass>,
    cells: Vec<Vec<GridCell>>,
    /// Display order: indices into `rs.rows`.
    order: Vec<usize>,
    sort: Option<(usize, ColumnSort)>,
}

impl ResultSetDelegate {
    pub fn new(rs: Arc<ResultSet>) -> Self {
        let classes: Vec<TypeClass> = rs
            .columns
            .iter()
            .map(|c| c.type_name.as_deref().map_or(TypeClass::Text, classify))
            .collect();
        let cells = rs.rows.iter().map(|r| build_cells(r, &classes)).collect();
        let order = (0..rs.rows.len()).collect();
        Self {
            rs,
            classes,
            cells,
            order,
            sort: None,
        }
    }

    /// True when the result was capped (a "truncated" footer is shown).
    #[cfg(test)]
    pub fn truncated(&self) -> bool {
        self.rs.truncated
    }

    fn resort(&mut self) {
        self.order = (0..self.rs.rows.len()).collect();
        if let Some((col, dir)) = self.sort
            && dir != ColumnSort::Default
        {
            let class = self.classes.get(col).copied().unwrap_or(TypeClass::Text);
            let rows = &self.rs.rows;
            self.order.sort_by(|a, b| {
                let o = compare_values(class, rows[*a][col].as_str(), rows[*b][col].as_str());
                if dir == ColumnSort::Descending
                    && rows[*a][col].as_str().is_some()
                    && rows[*b][col].as_str().is_some()
                {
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
        self.rs.rows.len()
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

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let src = self.order.get(row_ix).copied().unwrap_or(row_ix);
        match self.cells.get(src).and_then(|r| r.get(col_ix)) {
            Some(c) => render_cell(c, &EditState::Normal, false, cx),
            None => div().into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use saveslot_core::{Cell, ColumnMeta};

    fn rs() -> Arc<ResultSet> {
        let col = |n: &str, t: &str| ColumnMeta {
            name: n.into(),
            type_oid: 0,
            type_name: Some(t.into()),
            origin: None,
        };
        Arc::new(ResultSet {
            columns: vec![col("n", "integer"), col("s", "text")],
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
    fn numeric_columns_sort_numerically_and_nulls_stay_last() {
        let mut d = ResultSetDelegate::new(rs());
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
}
