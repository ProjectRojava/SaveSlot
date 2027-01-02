//! Editing state and operations of the paged grid (design §10): the buffered [`ChangeSet`], pending
//! values shown in place, new rows pinned at the top, and the single in-cell `Input`.
//!
//! Row indexes handed to the public methods are *display* rows: new rows come first, then the
//! paged rows (`display - n_new`). Changes are keyed by [`RowKey`], so paging and re-sorting cannot
//! misattribute an edit, and edited values survive page eviction because they live here.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use gpui_kit::component::input::InputState;
use gpui_kit::{AppContext as _, Context, Entity, SharedString, Window};
use saveslot_core::extract::{ExtractColumn, ExtractIdentity};
use saveslot_core::{
    Cell, CellInput, CellRange, ChangeRef, ChangeSet, ColumnDef, ColumnFormat, Generated,
    RowIdentity, RowKey, TableDescription, TypeClass, bulk, classify, dialect_for,
};

use super::{GridCell, PagedTableDelegate};
use crate::grid::cell::EditState;

/// The cell being edited and its input.
pub struct Editing {
    pub row: usize,
    pub col: usize,
    pub input: Entity<InputState>,
    /// The text that means "no change": the value the editor opened with. `None` when typing
    /// replaced it. A NULL cell opens empty, so committing it untouched must not store `''`.
    unchanged: Option<String>,
}

#[derive(Default)]
pub struct EditBuffer {
    pub desc: Option<Arc<TableDescription>>,
    /// Why there is no description: the server refused or failed to describe the table.
    pub desc_error: Option<String>,
    pub read_only_profile: bool,
    pub changes: ChangeSet,
    /// Failures from the last apply, shown on the change they belong to.
    pub errors: HashMap<ChangeRef, SharedString>,
    pub editing: Option<Editing>,
}

/// What `render_td` draws for a cell.
pub struct CellView {
    pub cell: GridCell,
    pub state: EditState,
}

enum Loc {
    New(u64),
    Paged(usize),
}

fn grid_cell(v: Option<&str>, class: TypeClass, format: Option<&ColumnFormat>) -> GridCell {
    let c = match v {
        Some(t) => Cell::text(t),
        None => Cell::Null,
    };
    super::super::cell::grid_cell(&c, class, format)
}

impl PagedTableDelegate {
    pub fn set_description(&mut self, d: Arc<TableDescription>, read_only_profile: bool) {
        self.edit.desc = Some(d);
        self.edit.desc_error = None;
        self.edit.read_only_profile = read_only_profile;
        self.rebuild_links();
    }

    /// The table could not be described: the grid stays read-only and says why.
    pub fn set_description_error(&mut self, message: String, read_only_profile: bool) {
        self.edit.desc = None;
        self.edit.desc_error = Some(message);
        self.edit.read_only_profile = read_only_profile;
        self.rebuild_links();
    }

    /// True when describing the table failed (as opposed to never having been tried).
    pub fn description_failed(&self) -> bool {
        self.edit.desc.is_none() && self.edit.desc_error.is_some()
    }

    pub fn description(&self) -> Option<&Arc<TableDescription>> {
        self.edit.desc.as_ref()
    }

    /// Why this grid cannot be edited, or `None` when it can.
    pub fn read_only_reason(&self) -> Option<String> {
        if self.edit.read_only_profile {
            return Some("this connection is read-only".into());
        }
        match &self.edit.desc {
            None => Some(match &self.edit.desc_error {
                Some(e) => format!("could not read the table definition ({e})"),
                None => "the table definition is still loading".into(),
            }),
            Some(d) => match &d.row_identity {
                RowIdentity::None { reason } => Some(reason.clone()),
                _ => None,
            },
        }
    }

    pub fn is_editable(&self) -> bool {
        self.read_only_reason().is_none()
    }

    pub fn changes(&self) -> &ChangeSet {
        &self.edit.changes
    }

    pub fn pending_count(&self) -> usize {
        self.edit.changes.len()
    }

    pub fn identity_columns(&self) -> Vec<String> {
        self.edit
            .desc
            .as_ref()
            .and_then(|d| d.row_identity.columns().map(<[String]>::to_vec))
            .unwrap_or_default()
    }

    pub(super) fn n_new(&self) -> usize {
        self.edit.changes.new_row_count()
    }

    fn loc(&self, row: usize) -> Loc {
        match self.edit.changes.inserts().nth(row) {
            Some((id, _)) if row < self.n_new() => Loc::New(id),
            _ => Loc::Paged(row - self.n_new()),
        }
    }

    pub fn col_def(&self, col: usize) -> Option<&ColumnDef> {
        let name = self.column_name(col)?;
        self.edit.desc.as_ref()?.column(name)
    }

    /// Positions of the identity columns in a page row (hidden identity columns are fetched as
    /// extra trailing columns, see `make_request`).
    pub(super) fn identity_page_indexes(&self) -> Vec<usize> {
        let ids = self.identity_columns();
        let shown = self.headers();
        let mut extra = 0;
        ids.iter()
            .map(|c| match shown.iter().position(|h| h == c) {
                Some(i) => i,
                None => {
                    extra += 1;
                    shown.len() + extra - 1
                }
            })
            .collect()
    }

    /// Identity column names missing from the visible columns (fetched in addition).
    pub(super) fn extra_identity_columns(&self) -> Vec<String> {
        let shown = self.headers();
        self.identity_columns()
            .into_iter()
            .filter(|c| !shown.contains(c))
            .collect()
    }

    /// The row identity of `range`'s rows for "Copy as SQL UPDATE": `None` without one.
    pub fn extract_identity(&self, range: CellRange) -> Option<ExtractIdentity> {
        let names = self.identity_columns();
        if names.is_empty() {
            return None;
        }
        let columns = names
            .iter()
            .map(|n| ExtractColumn {
                name: n.clone(),
                class: self
                    .meta
                    .iter()
                    .find(|m| m.name == *n)
                    .map_or(TypeClass::Other, |m| classify(&m.type_name)),
            })
            .collect();
        let keys = range
            .row_range()
            .map(|r| match self.loc(r) {
                Loc::New(_) => None,
                Loc::Paged(prow) => self.key_of(prow).map(|k| k.0),
            })
            .collect();
        Some(ExtractIdentity { columns, keys })
    }

    fn key_of(&self, prow: usize) -> Option<RowKey> {
        let idx = self.identity_page_indexes();
        if idx.is_empty() {
            return None;
        }
        let (p, i) = self.page_row(prow)?;
        let row = &p.raw.rows[i];
        idx.iter()
            .map(|ix| row.get(*ix)?.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
            .map(RowKey)
    }

    /// The loaded (original) text of a paged cell.
    fn original(&self, prow: usize, col: usize) -> Option<Option<String>> {
        let (p, i) = self.page_row(prow)?;
        Some(p.raw.rows[i].get(col)?.as_str().map(str::to_owned))
    }

    /// The text to copy / inspect for a display cell, with pending edits applied.
    /// The value of column `name` in display row `row`, for foreign-key navigation: the stored
    /// value when `stored` (other rows reference what is saved), else what the grid shows,
    /// pending edits included. `None` when the column is not shown or the row has no stored value
    /// (a new row) or is not loaded.
    pub fn value_by_name(&self, row: usize, name: &str, stored: bool) -> Option<Option<String>> {
        let col = (0..self.shown_len()).find(|c| self.column_name(*c) == Some(name))?;
        if !stored {
            return self.effective_value(row, col);
        }
        match self.loc(row) {
            Loc::New(_) => None,
            Loc::Paged(prow) => self.original(prow, col),
        }
    }

    pub fn effective_value(&self, row: usize, col: usize) -> Option<Option<String>> {
        match self.loc(row) {
            Loc::New(id) => {
                let name = self.column_name(col)?;
                Some(match self.edit.changes.new_row(id)?.values.get(name) {
                    Some(CellInput::Value(v)) => Some(v.clone()),
                    _ => None,
                })
            }
            Loc::Paged(prow) => {
                if let (Some(key), Some(name)) = (self.key_of(prow), self.column_name(col))
                    && let Some(p) = self.edit.changes.pending_value(&key, name)
                {
                    return Some(match p {
                        CellInput::Value(v) => Some(v.clone()),
                        _ => None,
                    });
                }
                self.original(prow, col)
            }
        }
    }

    /// Cell content and edit state for rendering. `None` when the row's page is not loaded.
    pub fn cell_view(&self, row: usize, col: usize) -> Option<CellView> {
        let class = self.column_class(col);
        let format = self.column_format(col);
        let name = self.column_name(col)?.to_owned();
        match self.loc(row) {
            Loc::New(id) => {
                let state = match self.edit.errors.get(&ChangeRef::Insert(id)) {
                    Some(e) => EditState::Error(e.clone()),
                    None => EditState::Inserted,
                };
                let cell = match self.edit.changes.new_row(id)?.values.get(&name) {
                    Some(CellInput::Value(v)) => grid_cell(Some(v), class, format),
                    Some(CellInput::Null) => grid_cell(None, class, format),
                    Some(CellInput::Default) | None => {
                        let has_default = self.col_def(col).is_some_and(|c| {
                            c.default.is_some() || !matches!(c.generated, Generated::None)
                        });
                        GridCell {
                            text: if has_default {
                                "DEFAULT".into()
                            } else {
                                "".into()
                            },
                            is_null: has_default,
                            right: false,
                        }
                    }
                };
                Some(CellView { cell, state })
            }
            Loc::Paged(prow) => {
                let (p, i) = self.page_row(prow)?;
                let base = p.cells[i].get(col)?.clone();
                let Some(key) = self.key_of(prow) else {
                    return Some(CellView {
                        cell: base,
                        state: EditState::Normal,
                    });
                };
                if self.edit.changes.is_deleted(&key) {
                    let state = match self.edit.errors.get(&ChangeRef::Delete(key)) {
                        Some(e) => EditState::Error(e.clone()),
                        None => EditState::Deleted,
                    };
                    return Some(CellView { cell: base, state });
                }
                if let Some(pending) = self.edit.changes.pending_value(&key, &name) {
                    let cell = match pending {
                        CellInput::Value(v) => grid_cell(Some(v), class, format),
                        CellInput::Null => grid_cell(None, class, format),
                        CellInput::Default => GridCell {
                            text: "DEFAULT".into(),
                            is_null: true,
                            right: false,
                        },
                    };
                    let state = match self.edit.errors.get(&ChangeRef::Update(key)) {
                        Some(e) => EditState::Error(e.clone()),
                        None => EditState::Modified,
                    };
                    return Some(CellView { cell, state });
                }
                // An unchanged cell of a row with a failed update still carries the row error.
                Some(CellView {
                    cell: base,
                    state: EditState::Normal,
                })
            }
        }
    }

    fn require_editable(&self) -> Result<(), String> {
        self.read_only_reason().map_or(Ok(()), |r| {
            Err(format!("This table cannot be edited: {r}."))
        })
    }

    fn writable_col(&self, col: usize) -> Result<&ColumnDef, String> {
        if let Some(name) = self.column_name(col).filter(|n| self.is_virtual(n)) {
            return Err(format!("\"{name}\" is a virtual column."));
        }
        let def = self.col_def(col).ok_or("unknown column")?;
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

    // ---- operations ---------------------------------------------------------------------------

    /// Set a cell of a display row.
    pub fn set_input(&mut self, row: usize, col: usize, input: CellInput) -> Result<(), String> {
        self.require_editable()?;
        let def = self.writable_col(col)?.clone();
        if matches!(input, CellInput::Null) && !def.nullable {
            return Err(format!("\"{}\" is NOT NULL.", def.name));
        }
        // What the planner would write, so the cell shows it and the stored value is no change.
        let input = match input {
            CellInput::Value(v) => {
                CellInput::Value(dialect_for(self.engine()).stored_text(&def.type_name, v))
            }
            other => other,
        };
        match self.loc(row) {
            Loc::New(id) => self
                .edit
                .changes
                .set_new_cell(id, &def.name, Some(input))
                .map_err(|_| "That new row no longer exists.".to_owned()),
            Loc::Paged(prow) => {
                if matches!(input, CellInput::Default) {
                    return Err("DEFAULT can only be set in new rows.".into());
                }
                let key = self
                    .key_of(prow)
                    .ok_or("This row's identity is not loaded.")?;
                let original = self.original(prow, col).ok_or("This row is not loaded.")?;
                self.edit.errors.remove(&ChangeRef::Update(key.clone()));
                let input = saveslot_core::value_edit::keep_stored_bool(
                    self.column_class(col),
                    original.as_deref(),
                    input,
                );
                self.edit
                    .changes
                    .set_cell(&key, &def.name, original, input)
                    .map_err(|_| "This row is marked for deletion; revert that first.".to_owned())
            }
        }
    }

    #[cfg(test)]
    pub fn set_null(&mut self, row: usize, col: usize) -> Result<(), String> {
        self.set_input(row, col, CellInput::Null)
    }

    pub fn set_default(&mut self, row: usize, col: usize) -> Result<(), String> {
        self.require_editable()?;
        let def = self.writable_col(col)?;
        if def.default.is_none() && def.generated == Generated::None {
            return Err(format!("\"{}\" has no default.", def.name));
        }
        self.set_input(row, col, CellInput::Default)
    }

    pub fn revert_cell(&mut self, row: usize, col: usize) {
        let Some(name) = self.column_name(col).map(str::to_owned) else {
            return;
        };
        match self.loc(row) {
            Loc::New(id) => {
                let _ = self.edit.changes.set_new_cell(id, &name, None);
            }
            Loc::Paged(prow) => {
                if let Some(key) = self.key_of(prow) {
                    self.edit.changes.revert_cell(&key, &name);
                    self.edit.errors.remove(&ChangeRef::Update(key));
                }
            }
        }
    }

    pub fn revert_row(&mut self, row: usize) {
        match self.loc(row) {
            Loc::New(id) => {
                self.edit.changes.remove_new_row(id);
                self.edit.errors.remove(&ChangeRef::Insert(id));
            }
            Loc::Paged(prow) => {
                if let Some(key) = self.key_of(prow) {
                    self.edit.changes.revert_row(&key);
                    self.edit.errors.remove(&ChangeRef::Update(key.clone()));
                    self.edit.errors.remove(&ChangeRef::Delete(key));
                }
            }
        }
    }

    /// Mark a row for deletion (a new row is simply removed).
    pub fn delete_row(&mut self, row: usize) -> Result<(), String> {
        self.require_editable()?;
        match self.loc(row) {
            Loc::New(id) => {
                self.edit.changes.remove_new_row(id);
                Ok(())
            }
            Loc::Paged(prow) => {
                let key = self
                    .key_of(prow)
                    .ok_or("This row's identity is not loaded.")?;
                if self.edit.changes.is_deleted(&key) {
                    self.edit.changes.unmark_delete(&key);
                    return Ok(());
                }
                // The optimistic check compares every visible column of the loaded row.
                let mut originals = BTreeMap::new();
                for c in 0..self.headers().len() {
                    if let (Some(n), Some(v)) = (self.column_name(c), self.original(prow, c))
                        && !self.is_virtual(n)
                    {
                        originals.insert(n.to_owned(), v);
                    }
                }
                self.edit.changes.mark_delete(&key, originals);
                Ok(())
            }
        }
    }

    /// Add an empty new row at the top; returns its display row (0).
    pub fn insert_row(&mut self) -> Result<usize, String> {
        self.require_editable()?;
        self.edit.changes.add_row();
        Ok(0)
    }

    pub fn discard_changes(&mut self) {
        self.edit.changes.discard_all();
        self.edit.errors.clear();
        self.edit.editing = None;
    }

    /// Booleans cycle true → false → NULL (NULL only if nullable) → true.
    pub fn toggle_bool(&mut self, row: usize, col: usize) -> Result<(), String> {
        if self.column_class(col) != TypeClass::Bool {
            return Err("Space toggles boolean cells only.".into());
        }
        let nullable = self.col_def(col).is_none_or(|c| c.nullable);
        let cur = self.effective_value(row, col).unwrap_or(None);
        let next = match cur.as_deref() {
            Some("true" | "t" | "1") => CellInput::Value("false".into()),
            Some("false" | "f" | "0") if nullable => CellInput::Null,
            _ => CellInput::Value("true".into()),
        };
        self.set_input(row, col, next)
    }

    // ---- bulk operations (Phase 12h, ADR-042) --------------------------------------------------

    /// Run `op` on the change set; if it fails, the change set and the apply errors are put back,
    /// so a bulk operation changes all of its cells or none of them.
    fn all_or_nothing<T>(
        &mut self,
        op: impl FnOnce(&mut Self) -> Result<T, String>,
    ) -> Result<T, String> {
        let saved = (self.edit.changes.clone(), self.edit.errors.clone());
        let r = op(self);
        if r.is_err() {
            (self.edit.changes, self.edit.errors) = saved;
        }
        r
    }

    /// The column name and display row of a failing cell, for bulk error messages.
    fn cell_error(&self, row: usize, col: usize, msg: String) -> String {
        let name = self.column_name(col).unwrap_or("?");
        format!("Row {}, column \"{name}\": {msg}", row + 1)
    }

    /// Set every cell of `range` to `input` (`Default` only where the column has one).
    pub fn set_range(&mut self, range: CellRange, input: CellInput) -> Result<usize, String> {
        self.require_editable()?;
        self.all_or_nothing(|d| {
            for row in range.row_range() {
                for col in range.col_range() {
                    let r = match input {
                        CellInput::Default => d.set_default(row, col),
                        _ => d.set_input(row, col, input.clone()),
                    };
                    r.map_err(|m| d.cell_error(row, col, m))?;
                }
            }
            Ok(range.cell_count())
        })
    }

    pub fn revert_range(&mut self, range: CellRange) {
        for row in range.row_range() {
            for col in range.col_range() {
                self.revert_cell(row, col);
            }
        }
    }

    /// Revert every row of `range`, last first: reverting a new row removes it, which moves the
    /// rows after it up.
    pub fn revert_rows(&mut self, range: CellRange) {
        for row in range.row_range().rev() {
            self.revert_row(row);
        }
    }

    /// Mark the rows of `range` for deletion, or unmark them when all are marked already. New rows
    /// in the range are removed (last first, so the display rows before them stay put).
    pub fn delete_rows(&mut self, range: CellRange) -> Result<usize, String> {
        self.require_editable()?;
        let marked = |d: &Self, row: usize| match d.loc(row) {
            Loc::New(_) => false,
            Loc::Paged(prow) => d
                .key_of(prow)
                .is_some_and(|k| d.edit.changes.is_deleted(&k)),
        };
        let all_marked = range.row_range().all(|r| marked(self, r));
        self.all_or_nothing(|d| {
            for row in range.row_range().rev() {
                if all_marked || !marked(d, row) {
                    d.delete_row(row)
                        .map_err(|m| format!("Row {}: {m}", row + 1))?;
                }
            }
            Ok(range.row_range().count())
        })
    }

    /// `Ctrl+D`: copy the top row of `range` into the rows below it; with one row selected, copy
    /// the row above into it.
    pub fn fill_down(&mut self, range: CellRange) -> Result<usize, String> {
        self.require_editable()?;
        let (source, targets) = if range.rows.0 == range.rows.1 {
            let row = range.rows.0;
            let above = row
                .checked_sub(1)
                .ok_or("There is no row above to copy from.")?;
            (above, row..=row)
        } else {
            (range.rows.0, range.rows.0 + 1..=range.rows.1)
        };
        let values: Vec<(usize, Option<String>)> = range
            .col_range()
            .map(|col| {
                self.effective_value(source, col)
                    .map(|v| (col, v))
                    .ok_or_else(|| format!("Row {} is not loaded yet.", source + 1))
            })
            .collect::<Result<_, _>>()?;
        self.all_or_nothing(|d| {
            let mut n = 0;
            for row in targets {
                for (col, v) in &values {
                    d.set_input(row, *col, bulk::input_of(v.clone()))
                        .map_err(|m| d.cell_error(row, *col, m))?;
                    n += 1;
                }
            }
            Ok(n)
        })
    }

    /// A new row pre-filled from display row `row`, without its identity, identity and generated
    /// columns. Returns the new row's display row.
    pub fn clone_row(&mut self, row: usize) -> Result<usize, String> {
        self.require_editable()?;
        let desc = self
            .edit
            .desc
            .clone()
            .ok_or("The table is not described yet.")?;
        let values: Vec<(String, Option<String>)> = (0..self.shown_len())
            .filter(|col| !self.is_virtual_col(*col))
            .map(|col| {
                let name = self.column_name(col).unwrap_or_default().to_owned();
                self.effective_value(row, col)
                    .map(|v| (name, v))
                    .ok_or_else(|| format!("Row {} is not loaded yet.", row + 1))
            })
            .collect::<Result<_, _>>()?;
        let id = self.edit.changes.add_row();
        for (name, input) in bulk::clone_values(&desc, &values) {
            let _ = self.edit.changes.set_new_cell(id, &name, Some(input));
        }
        Ok(self.n_new() - 1)
    }

    /// Paste `text` onto the grid at `range` (see `bulk::place`). Returns the cells set.
    pub fn paste_into(&mut self, text: &str, range: CellRange) -> Result<usize, String> {
        self.require_editable()?;
        let grid = bulk::parse_paste(text);
        let placements = bulk::place(&grid, range, self.display_rows(), self.shown_len())
            .map_err(|e| e.to_string())?;
        self.all_or_nothing(|d| {
            for p in &placements {
                d.set_input(p.row, p.col, bulk::input_of(p.value.clone()))
                    .map_err(|m| d.cell_error(p.row, p.col, m))?;
            }
            Ok(placements.len())
        })
    }

    /// The columns new rows can set, in grid order: generated and `GENERATED ALWAYS` identity
    /// columns are left out.
    pub fn insertable_columns(&self) -> Vec<String> {
        (0..self.shown_len())
            .filter(|c| self.writable_col(*c).is_ok())
            .filter_map(|c| self.column_name(c).map(str::to_owned))
            .collect()
    }

    /// Add one new row per entry of `rows`. An empty field (NULL) in a NOT NULL column that has a
    /// default is left to the default; without one it is refused, naming the row.
    pub fn add_new_rows(
        &mut self,
        rows: Vec<BTreeMap<String, CellInput>>,
    ) -> Result<usize, String> {
        self.require_editable()?;
        let desc = self
            .edit
            .desc
            .clone()
            .ok_or("The table is not described yet.")?;
        let n = rows.len();
        self.all_or_nothing(|d| {
            for (i, values) in rows.into_iter().enumerate() {
                let id = d.edit.changes.add_row();
                for (name, input) in values {
                    let def = desc
                        .column(&name)
                        .ok_or_else(|| format!("There is no column \"{name}\"."))?;
                    if input == CellInput::Null && !def.nullable {
                        if def.default.is_some() || def.generated != Generated::None {
                            continue;
                        }
                        return Err(format!(
                            "Pasted row {}: \"{name}\" is NOT NULL and the field is empty.",
                            i + 1
                        ));
                    }
                    let _ = d.edit.changes.set_new_cell(id, &name, Some(input));
                }
            }
            Ok(n)
        })
    }

    /// The change auto-submit should apply next (ADR-042): an update or delete, or a new row the
    /// selection has left (`focus_row`), oldest first. Changes whose last apply failed wait for
    /// the next edit, which clears the failure.
    pub fn next_submit(&self, focus_row: Option<usize>) -> Option<ChangeRef> {
        let failed = |r: &ChangeRef| self.edit.errors.contains_key(r);
        let focused_new = focus_row.and_then(|r| match self.loc(r) {
            Loc::New(id) => Some(id),
            Loc::Paged(_) => None,
        });
        self.edit
            .changes
            .updates()
            .map(|(k, _)| ChangeRef::Update(k.clone()))
            .chain(
                self.edit
                    .changes
                    .deletes()
                    .map(|(k, _)| ChangeRef::Delete(k.clone())),
            )
            .chain(
                self.edit
                    .changes
                    .inserts()
                    .filter(|(id, row)| Some(*id) != focused_new && !row.values.is_empty())
                    .map(|(id, _)| ChangeRef::Insert(id)),
            )
            .find(|r| !failed(r))
    }

    /// Drop change `r` after auto-submit applied `applied`, unless it was edited meanwhile.
    pub fn forget_applied(&mut self, r: &ChangeRef, applied: &ChangeSet) {
        if bulk::only(&self.edit.changes, r) != *applied {
            return;
        }
        match r {
            ChangeRef::Update(k) => self.edit.changes.revert_row(k),
            ChangeRef::Delete(k) => self.edit.changes.unmark_delete(k),
            ChangeRef::Insert(id) => self.edit.changes.remove_new_row(*id),
        }
    }

    /// Does the cell need the full inspector to edit (multi-line, long or JSON)?
    pub fn needs_inspector(&self, row: usize, col: usize) -> bool {
        let class = self.column_class(col);
        let v = self.effective_value(row, col).flatten().unwrap_or_default();
        class == TypeClass::Json || v.contains('\n') || v.chars().count() > 200
    }

    // ---- the in-cell input -----------------------------------------------------------------------------

    pub fn begin_edit(
        &mut self,
        row: usize,
        col: usize,
        initial: Option<String>,
        window: &mut Window,
        cx: &mut Context<gpui_kit::component::table::TableState<Self>>,
    ) -> Result<(), String> {
        self.require_editable()?;
        self.writable_col(col)?;
        if self.loaded_row_missing(row) {
            return Err("This row is not loaded yet.".into());
        }
        let current = self.effective_value(row, col).flatten();
        let null = initial.is_none() && current.is_none();
        let (text, unchanged) = match initial {
            Some(typed) => (typed, None),
            None => {
                let t = current.unwrap_or_default();
                (t.clone(), Some(t))
            }
        };
        let placeholder = null.then(|| crate::grid::cell::null_text(cx, &"NULL".into()));
        let input = cx.new(|cx| {
            let s = InputState::new(window, cx);
            match placeholder {
                Some(p) => s.placeholder(p),
                None => s,
            }
        });
        input.update(cx, |s, cx| s.set_value(text, window, cx));
        input.update(cx, |s, cx| s.focus(window, cx));
        self.edit.editing = Some(Editing {
            row,
            col,
            input,
            unchanged,
        });
        Ok(())
    }

    /// End the in-cell edit without storing it, returning the cell and the text typed so far (to
    /// carry on in the full editor).
    pub fn take_edit(&mut self, cx: &gpui_kit::App) -> Option<(usize, usize, String)> {
        let e = self.edit.editing.take()?;
        let text = e.input.read(cx).value().to_string();
        Some((e.row, e.col, text))
    }

    fn loaded_row_missing(&self, row: usize) -> bool {
        matches!(self.loc(row), Loc::Paged(p) if self.page_row(p).is_none())
    }

    #[cfg(test)]
    pub fn evict_all_pages_for_test(&mut self) {
        self.pages.clear();
    }

    /// Pages after the first that were fetched by OFFSET rather than by key (ADR-035).
    #[cfg(test)]
    pub fn offset_fetches_for_test(&self) -> usize {
        self.offset_fetches
    }

    pub fn editing_input(&self) -> Option<Entity<InputState>> {
        self.edit.editing.as_ref().map(|e| e.input.clone())
    }

    pub fn columns_len(&self) -> usize {
        self.shown_len()
    }

    /// Rows in the grid: new rows plus paged rows.
    pub fn display_rows(&self) -> usize {
        self.total_rows() + self.n_new()
    }

    pub fn editing_cell(&self) -> Option<(usize, usize)> {
        self.edit.editing.as_ref().map(|e| (e.row, e.col))
    }

    pub fn cancel_edit(&mut self) {
        self.edit.editing = None;
    }

    /// Store the input's text into the change buffer. Returns the cell that was edited.
    pub fn commit_edit(&mut self, cx: &gpui_kit::App) -> Result<Option<(usize, usize)>, String> {
        let Some(e) = self.edit.editing.take() else {
            return Ok(None);
        };
        let text = e.input.read(cx).value().to_string();
        if e.unchanged.as_deref() != Some(text.as_str()) {
            self.set_input(e.row, e.col, CellInput::Value(text))?;
        }
        Ok(Some((e.row, e.col)))
    }
}
