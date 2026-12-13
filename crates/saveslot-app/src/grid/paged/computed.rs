//! Virtual columns in the grid (Phase 14p, ADR-069): columns that are an expression SaveSlot
//! keeps, not a column of the table. They are shown after the table's own, read-only, and are
//! left out of everything that writes SQL about the table's columns.

use super::*;

/// What the header shows where a real column shows its type.
const VIRTUAL_TYPE: &str = "virtual";

impl PagedTableDelegate {
    pub fn is_virtual(&self, name: &str) -> bool {
        self.computed.iter().any(|(n, _)| n == name)
    }

    pub fn is_virtual_col(&self, col: usize) -> bool {
        self.column_name(col).is_some_and(|n| self.is_virtual(n))
    }

    /// The names of the table's own columns.
    pub fn stored_column_names(&self) -> impl Iterator<Item = &str> + Clone {
        self.meta
            .iter()
            .map(|c| c.name.as_str())
            .filter(|n| !self.is_virtual(n))
    }

    /// Replace the virtual columns, `(name, expression)`. One named like a real column is left
    /// out. `true` when the columns changed: the loaded rows are then dropped, and the caller
    /// loads them again.
    pub fn set_virtual_columns(&mut self, declared: Vec<(String, String)>) -> bool {
        let stored: Vec<TableColumn> = self
            .meta
            .iter()
            .filter(|c| !self.is_virtual(&c.name))
            .cloned()
            .collect();
        // A row key is read by name: an expression must never stand in for it.
        let identity = self.identity_columns();
        let declared: Vec<(String, String)> = declared
            .into_iter()
            .filter(|(name, _)| !stored.iter().any(|c| &c.name == name) && !identity.contains(name))
            .collect();
        if declared == self.computed {
            return false;
        }
        self.meta = stored;
        self.meta
            .extend(declared.iter().map(|(name, _)| TableColumn {
                name: name.clone(),
                type_name: VIRTUAL_TYPE.into(),
                type_oid: 0,
                hidden: false,
                pk_position: None,
                not_null: false,
            }));
        self.computed = declared;
        self.recompute_shown();
        self.anchor = None;
        self.focus = None;
        self.find = None;
        self.pages.clear();
        self.bounds.clear();
        true
    }
}
