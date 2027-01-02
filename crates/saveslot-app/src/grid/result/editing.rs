//! Editing an editable query result (Phase 12j, ADR-044): the same change set, row identity and
//! planner as a table tab. Only existing rows: cells are set or reverted and rows are marked for
//! deletion; new rows belong in the table's own tab. Rows are found by their identity columns,
//! so the local sort and filters do not matter.

use std::collections::{BTreeMap, HashMap};

use gpui_kit::SharedString;
use saveslot_core::result_edit::ResultEdit;
use saveslot_core::{
    Cell, CellInput, ChangeRef, ChangeSet, ColumnDef, Generated, RowKey, TableDescription,
};

use super::ResultSetDelegate;
use crate::grid::cell::{EditState, GridCell, grid_cell};

/// The edit state of an editable result.
pub struct ResultEditing {
    pub map: ResultEdit,
    pub desc: TableDescription,
    pub changes: ChangeSet,
    /// The last apply's error, on the change it belongs to.
    pub errors: HashMap<ChangeRef, SharedString>,
}

impl ResultEditing {
    pub fn new(map: ResultEdit, desc: TableDescription) -> Self {
        Self {
            map,
            desc,
            changes: ChangeSet::new(),
            errors: HashMap::new(),
        }
    }
}

impl ResultSetDelegate {
    pub fn set_editing(&mut self, editing: Option<ResultEditing>) {
        self.edit = editing;
    }

    pub fn editing(&self) -> Option<&ResultEditing> {
        self.edit.as_ref()
    }

    pub fn editing_mut(&mut self) -> Option<&mut ResultEditing> {
        self.edit.as_mut()
    }

    pub fn pending_count(&self) -> usize {
        self.edit.as_ref().map_or(0, |e| e.changes.len())
    }

    pub fn discard_changes(&mut self) {
        if let Some(e) = &mut self.edit {
            e.changes = ChangeSet::new();
            e.errors.clear();
        }
    }

    fn source_row(&self, row: usize) -> Option<&[Cell]> {
        self.rs.rows.get(*self.order.get(row)?).map(Vec::as_slice)
    }

    fn key_at(&self, row: usize) -> Option<RowKey> {
        self.edit.as_ref()?.map.key_of(self.source_row(row)?)
    }

    /// The table column behind result column `col`, if it can be written.
    fn writable(&self, col: usize) -> Result<&ColumnDef, String> {
        let e = self.edit.as_ref().ok_or("This result cannot be edited.")?;
        let name = e.map.column(col).ok_or_else(|| {
            let shown = self.rs.columns.get(col).map_or("", |c| c.name.as_str());
            format!("\"{shown}\" is not a column of {}.", e.desc.object.name)
        })?;
        let def = e.desc.column(name).ok_or("unknown column")?;
        match def.generated {
            Generated::Stored(_) | Generated::Virtual(_) => {
                Err(format!("\"{}\" is a generated column.", def.name))
            }
            Generated::IdentityAlways => {
                Err(format!("\"{}\" is GENERATED ALWAYS AS IDENTITY.", def.name))
            }
            _ => Ok(def),
        }
    }

    /// Whether `col` of display row `row` can be edited, and the column's name if so.
    pub fn editable_cell(&self, row: usize, col: usize) -> Result<String, String> {
        let def = self.writable(col)?.name.clone();
        self.key_at(row).ok_or("This row's key is NULL.")?;
        Ok(def)
    }

    /// Set a cell of display row `row`.
    pub fn set_input(&mut self, row: usize, col: usize, input: CellInput) -> Result<(), String> {
        let def = self.writable(col)?.clone();
        if matches!(input, CellInput::Null) && !def.nullable {
            return Err(format!("\"{}\" is NOT NULL.", def.name));
        }
        if matches!(input, CellInput::Default) {
            return Err("DEFAULT can only be set in new rows.".into());
        }
        let key = self.key_at(row).ok_or("This row's key is NULL.")?;
        let original = self
            .source_row(row)
            .and_then(|r| r.get(col))
            .map(|c| c.as_str().map(str::to_owned))
            .ok_or("This row is not loaded.")?;
        let input = match input {
            CellInput::Value(v) => CellInput::Value(
                saveslot_core::dialect_for(self.engine()).stored_text(&def.type_name, v),
            ),
            other => other,
        };
        let e = self.edit.as_mut().ok_or("This result cannot be edited.")?;
        e.errors.remove(&ChangeRef::Update(key.clone()));
        e.changes
            .set_cell(&key, &def.name, original, input)
            .map_err(|_| "This row is marked for deletion; revert that first.".to_owned())
    }

    pub fn revert_cell(&mut self, row: usize, col: usize) {
        let (Some(key), Some(name)) = (
            self.key_at(row),
            self.edit
                .as_ref()
                .and_then(|e| e.map.column(col))
                .map(str::to_owned),
        ) else {
            return;
        };
        if let Some(e) = &mut self.edit {
            if e.changes.is_deleted(&key) {
                e.changes.unmark_delete(&key);
                e.errors.remove(&ChangeRef::Delete(key));
            } else {
                e.changes.revert_cell(&key, &name);
            }
        }
    }

    /// Mark display row `row` for deletion, or unmark it.
    pub fn toggle_delete(&mut self, row: usize) -> Result<(), String> {
        let key = self.key_at(row).ok_or("This row's key is NULL.")?;
        // The optimistic check compares every table column the row shows.
        let originals: BTreeMap<String, Option<String>> = match self.source_row(row) {
            Some(r) => r
                .iter()
                .enumerate()
                .filter_map(|(i, c)| {
                    let name = self.edit.as_ref()?.map.column(i)?;
                    Some((name.to_owned(), c.as_str().map(str::to_owned)))
                })
                .collect(),
            None => return Err("This row is not loaded.".into()),
        };
        let e = self.edit.as_mut().ok_or("This result cannot be edited.")?;
        if e.changes.is_deleted(&key) {
            e.changes.unmark_delete(&key);
            e.errors.remove(&ChangeRef::Delete(key));
        } else {
            e.changes.mark_delete(&key, originals);
        }
        Ok(())
    }

    /// The cell to draw at display position (`row`, `col`), with its edit state.
    pub(super) fn edited_cell(
        &self,
        row: usize,
        col: usize,
        base: &GridCell,
    ) -> (GridCell, EditState) {
        let unchanged = (base.clone(), EditState::Normal);
        let (Some(e), Some(key)) = (&self.edit, self.key_at(row)) else {
            return unchanged;
        };
        if e.changes.is_deleted(&key) {
            let state = match e.errors.get(&ChangeRef::Delete(key)) {
                Some(m) => EditState::Error(m.clone()),
                None => EditState::Deleted,
            };
            return (base.clone(), state);
        }
        let Some(name) = e.map.column(col) else {
            return unchanged;
        };
        let Some(pending) = e.changes.pending_value(&key, name) else {
            return unchanged;
        };
        let class = self
            .classes
            .get(col)
            .copied()
            .unwrap_or(saveslot_core::TypeClass::Text);
        let cell = match pending {
            CellInput::Value(v) => grid_cell(&Cell::text(v.clone()), class, None),
            CellInput::Null | CellInput::Default => grid_cell(&Cell::Null, class, None),
        };
        let state = match e.errors.get(&ChangeRef::Update(key)) {
            Some(m) => EditState::Error(m.clone()),
            None => EditState::Modified,
        };
        (cell, state)
    }
}
