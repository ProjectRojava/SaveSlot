# ADR-042: Bulk edits are all-or-nothing buffered changes; paste reads TSV first; auto-submit applies one row per transaction

- **Status:** Accepted (Phase 12h). Builds on design §10 (buffered edits, one transaction per apply), ADR-009 (row identity), Phase 12f (range selection).

## Context

Phase 12h adds operations over the selected range (Set value, Set NULL, Set DEFAULT, Fill down, delete the selected rows), Clone row, paste into existing rows or as new rows, and an auto-submit mode. Questions:

1. What happens when part of a bulk operation is refused (NULL in a NOT NULL column, a deleted row, a generated column)?
2. How pasted text is read: spreadsheets put TSV on the clipboard, other tools CSV, and a single column has neither.
3. How auto-submit fits the safety model: edits are normally buffered and reviewed, production profiles confirm, ambiguous commits are never retried.

## Decision

- **Bulk operations are buffered edits, all or nothing.** They go through the same per-cell checks as typing (`set_input`, `set_default`, `delete_row`). If any cell is refused, the change set is restored to what it was before the operation and the message names the row and column. Nothing reaches the server until apply (or auto-submit).
- **Paste format:** `saveslot_core::bulk::parse_paste` reads TSV when the text has a tab (SaveSlot's own Copy and spreadsheets), CSV when every line splits into the same number (two or more) of CSV fields, otherwise one column. Quoted fields keep tabs, commas and line breaks; `""` is a quote. An empty unquoted field is NULL and a quoted empty field is the empty string, so a copied NULL pastes back as NULL (our Copy writes NULL and `''` both as an empty field, so `''` also pastes back as NULL).
- **Paste into rows:** the block starts at the selection's top-left cell; a single value fills the whole selection. A block wider or taller than the grid from there is refused (the message points to Paste as new rows), never cut silently.
- **Paste as new rows:** a first row whose fields all name columns is a header and maps by name; otherwise columns map by position over the insertable columns (generated and `GENERATED ALWAYS` identity columns are left out). When a header is found or the widths differ, a dialog shows the mapping (target column or Skip, with sample values, header on or off) before anything is added. An empty field for a NOT NULL column that has a default leaves the default to the server.
- **Clone row** copies the visible values except the row identity, identity and generated columns, which are left to their defaults or for the user to fill.
- **Auto-submit** is a per-tab toggle, off by default on every connection. Turning it on asks for confirmation on production-tagged profiles and is refused on read-only grids (the session refuses too). It applies one change at a time through the same planner and `apply`, each in its own transaction: an update or delete as soon as it is stored, a new row once the selection leaves it (and it has a value). On success that one change is removed from the buffer (unless it was edited while being applied) and the grid refreshes. A failed change stays pending and marked and is not resubmitted until it is edited again; an ambiguous commit also switches auto-submit off, so it is never retried.

## Consequences

- A paste of 1,000 rows is 1,000 pending inserts reviewed and applied in one transaction like any other edits; a bad row rolls all of them back.
- Marking a row for deletion drops its pending updates (as before); deleting the selected rows does the same for each row.
- Auto-submit trades the review step for speed; history still records every statement, and the status bar shows "Auto-submit" while it is on.
