//! Anchor + focus range selection for grids whose delegate has no other selection state (spike S6:
//! `DataTable` has none). Click sets both corners, Shift+click, drag and Shift+arrows move the
//! focus corner. The paged grid keeps the same two corners as fields of its own.

use saveslot_core::{CellRange, step_cell};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    anchor: Option<(usize, usize)>,
    focus: Option<(usize, usize)>,
}

impl Selection {
    pub fn range(&self) -> Option<CellRange> {
        Some(CellRange::from_corners(self.anchor?, self.focus?))
    }

    pub fn focus(&self) -> Option<(usize, usize)> {
        self.focus
    }

    pub fn has_anchor(&self) -> bool {
        self.anchor.is_some()
    }

    pub fn select(&mut self, row: usize, col: usize, extend: bool) {
        if !extend || self.anchor.is_none() {
            self.anchor = Some((row, col));
        }
        self.focus = Some((row, col));
    }

    /// Move the focus corner within a `rows` × `cols` grid; returns it for scrolling.
    pub fn extend(
        &mut self,
        delta: (isize, isize),
        rows: usize,
        cols: usize,
    ) -> Option<(usize, usize)> {
        let focus = self.focus.or(self.anchor)?;
        self.anchor.get_or_insert(focus);
        let next = step_cell(focus, delta, rows, cols);
        self.focus = Some(next);
        Some(next)
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_shift_click_and_arrows_shape_the_range() {
        let mut s = Selection::default();
        s.select(5, 1, true);
        assert_eq!(
            s.range(),
            Some(CellRange::single((5, 1))),
            "no anchor: extend starts one"
        );
        s.select(2, 3, true);
        assert_eq!(s.range(), Some(CellRange::from_corners((5, 1), (2, 3))));
        assert_eq!(
            s.extend((1, 1), 10, 4),
            Some((3, 3)),
            "the last column holds"
        );
        s.select(0, 0, false);
        assert_eq!(s.range(), Some(CellRange::single((0, 0))));
        s.clear();
        assert_eq!(s.range(), None);
    }
}
