# Phase 12h: Bulk editing and submit modes (GR-9, GR-10)

| | |
|---|---|
| **Parent** | [Phase 12](phase-12-grid-pro.md) §12.8 |
| **Depends on** | 12f (range selection) |
| **Unblocks** | none |
| **Size** | M |

## Work

- [ ] Set value / NULL / DEFAULT for all selected cells.
- [ ] Fill down (`Ctrl+D`); clone row (new insert pre-filled, identity columns cleared or defaulted); delete selected rows.
- [ ] Paste TSV/CSV into existing rows (updates aligned to the selection) or as new rows (inserts); preview dialog with column mapping when counts differ.
- [ ] Auto-submit mode: each committed row edit applies immediately (same planner, one transaction per row); never on by default for production-tagged profiles; the status bar shows "Auto-submit".

## Tests

- Unit/property: TSV/CSV paste parsing (quotes, embedded newlines, UTF-8), paste alignment.
- Integration: 1,000 pasted rows apply in one transaction; auto-submit refuses read-only profiles.

## Implementation notes

- Core: `saveslot-core::bulk` (ADR-042): `parse_paste` (TSV / CSV / one column, quotes, line breaks, NULL vs empty string), `place` (block at the selection's top-left; one value fills the selection; `PasteError::{TooWide, TooTall}`), `map_columns`/`new_rows` (header by name, else by position), `clone_values`, `only` (one change as its own change set). `ChangeSet::restore_new_row`. Unit and property tests (copied TSV pastes back; arbitrary text never panics and placements stay in the grid).
- Grid (`grid/paged/editing.rs`): `set_range`, `revert_range`, `revert_rows`, `delete_rows`, `fill_down`, `clone_row`, `paste_into`, `insertable_columns`, `add_new_rows`, all through `all_or_nothing`; `next_submit`/`forget_applied` for auto-submit.
- Data tab (`data_tab/bulk.rs`): actions `FillDown` (Ctrl+D), `PasteCells` (Ctrl+V), `PasteAsNewRows` (Ctrl+Shift+V), `CloneRow`, `SetSelectionValue`, `ToggleAutoSubmit`; Set NULL / DEFAULT, delete and revert now act on the selection. `SetValueDialog`, `PasteMapping`. Auto-submit: toolbar toggle, status-bar badge, production confirmation, read-only refusal, one change per apply, failed changes not retried until edited, ambiguous commit switches it off. Apply errors are reported by one shared `report_apply_error`.
- Tests: UI `bulk_edits_cover_the_selection` (SQLite), `pasting_1000_rows_applies_them_in_one_transaction` (acceptance, PostgreSQL and CockroachDB: 1,000 inserts, one bad row rolls all back, then 999 + 1 applied; header mapping dialog), `auto_submit_applies_rows_as_they_are_finished`, `auto_submit_is_refused_on_read_only_connections`.
- Not verified: none of this has been seen in a real window. The tests call the tab's methods (and set the selection through the delegate) instead of using keys, menus and the clipboard; the mapping dialog's selects were set through a test hook.

## Acceptance

Criterion 5: pasting 1,000 TSV rows creates 1,000 pending inserts, applied in one transaction under the v0.1 safety model.
