//! A table's column layout in the data view (Phase 12i, ADR-043): display order, hidden columns,
//! frozen leading columns and per-column display formats. Kept per table per profile in
//! `saveslot.db`. Columns are named, not numbered, so a layout survives columns being added,
//! dropped or reordered on the server: unknown names are ignored and new columns are shown after
//! the ones the layout orders.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::column_format::ColumnFormat;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColumnLayout {
    /// Display order; columns not listed follow in table order.
    pub order: Vec<String>,
    pub hidden: BTreeSet<String>,
    /// The first `frozen` shown columns stay in place when scrolling sideways.
    pub frozen: usize,
    pub formats: BTreeMap<String, ColumnFormat>,
}

impl ColumnLayout {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The positions in `names` (table order) in display order, hidden columns included.
    pub fn ordered(&self, names: &[&str]) -> Vec<usize> {
        let mut seen = BTreeSet::new();
        let mut out: Vec<usize> = self
            .order
            .iter()
            .filter_map(|n| names.iter().position(|m| m == n))
            .filter(|i| seen.insert(*i))
            .collect();
        out.extend((0..names.len()).filter(|i| seen.insert(*i)));
        out
    }

    fn is_hidden(&self, name: &str) -> bool {
        self.hidden.contains(name)
    }

    /// The positions in `names` (table order) to show, in display order. Never empty while
    /// `names` is not: if every column would be hidden, the hidden set is ignored.
    pub fn arrange(&self, names: &[&str]) -> Vec<usize> {
        let full = self.ordered(names);
        let visible: Vec<usize> = full
            .iter()
            .copied()
            .filter(|i| !self.is_hidden(names[*i]))
            .collect();
        if visible.is_empty() { full } else { visible }
    }

    /// Move the shown column at `from` to `to` (positions in [`arrange`](Self::arrange)'s
    /// result), as the grid's header drag does. A hidden column stays after the shown column it
    /// followed, so showing it again puts it back beside its neighbour.
    pub fn move_column(&mut self, names: &[&str], from: usize, to: usize) {
        let full = self.ordered(names);
        let mut shown = self.arrange(names);
        if from >= shown.len() || to >= shown.len() {
            return;
        }
        let c = shown.remove(from);
        shown.insert(to, c);
        // Hidden columns grouped under the shown column before them (`None`: before any).
        let mut attached: BTreeMap<Option<usize>, Vec<usize>> = BTreeMap::new();
        let mut last = None;
        for i in full {
            if shown.contains(&i) {
                last = Some(i);
            } else {
                attached.entry(last).or_default().push(i);
            }
        }
        let mut order: Vec<usize> = attached.remove(&None).unwrap_or_default();
        for i in shown {
            order.push(i);
            order.extend(attached.remove(&Some(i)).unwrap_or_default());
        }
        self.order = order.into_iter().map(|i| names[i].to_owned()).collect();
    }

    /// Show or hide `column`.
    pub fn set_hidden(&mut self, column: &str, hidden: bool) {
        if hidden {
            self.hidden.insert(column.to_owned());
        } else {
            self.hidden.remove(column);
        }
    }

    /// Set (or, with the default, remove) `column`'s format.
    pub fn set_format(&mut self, column: &str, format: ColumnFormat) {
        if format.is_default() {
            self.formats.remove(column);
        } else {
            self.formats.insert(column.to_owned(), format);
        }
    }

    pub fn format(&self, column: &str) -> Option<&ColumnFormat> {
        self.formats.get(column)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names<'a>(n: &'a [&'a str], ix: &[usize]) -> Vec<&'a str> {
        ix.iter().map(|i| n[*i]).collect()
    }

    #[test]
    fn arrange_orders_hides_and_tolerates_schema_changes() {
        let cols = ["id", "name", "qty", "note"];
        let mut l = ColumnLayout::default();
        assert_eq!(names(&cols, &l.arrange(&cols)), cols);
        l.order = vec!["note".into(), "gone".into(), "id".into(), "note".into()];
        l.hidden.insert("qty".into());
        assert_eq!(names(&cols, &l.arrange(&cols)), ["note", "id", "name"]);
        // Hiding everything shows everything rather than an empty grid.
        l.hidden = cols.iter().map(|c| (*c).to_owned()).collect();
        assert_eq!(l.arrange(&cols).len(), 4);
        assert!(l.arrange(&[]).is_empty());
    }

    #[test]
    fn moving_a_column_keeps_hidden_ones_beside_their_neighbours() {
        let cols = ["a", "b", "c", "d"];
        let mut l = ColumnLayout::default();
        l.move_column(&cols, 3, 0);
        assert_eq!(names(&cols, &l.arrange(&cols)), ["d", "a", "b", "c"]);
        l.set_hidden("b", true);
        assert_eq!(names(&cols, &l.arrange(&cols)), ["d", "a", "c"]);
        l.move_column(&cols, 2, 0);
        assert_eq!(l.order, ["c", "d", "a", "b"]);
        l.set_hidden("b", false);
        assert_eq!(names(&cols, &l.arrange(&cols)), ["c", "d", "a", "b"]);
        // Out of range does nothing.
        l.move_column(&cols, 7, 0);
        assert_eq!(l.order, ["c", "d", "a", "b"]);
    }

    #[test]
    fn default_formats_are_not_stored_and_layouts_round_trip() {
        let mut l = ColumnLayout::default();
        l.set_format("a", ColumnFormat::default());
        assert!(l.is_default());
        l.set_format(
            "a",
            ColumnFormat {
                grouping: true,
                ..Default::default()
            },
        );
        l.frozen = 1;
        let json = serde_json::to_string(&l).unwrap();
        assert_eq!(serde_json::from_str::<ColumnLayout>(&json).unwrap(), l);
        // Older or partial layouts read with defaults.
        assert_eq!(
            serde_json::from_str::<ColumnLayout>(r#"{"frozen":2}"#)
                .unwrap()
                .frozen,
            2
        );
    }
}
