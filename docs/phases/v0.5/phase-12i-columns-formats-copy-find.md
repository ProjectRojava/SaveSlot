# Phase 12i: Columns, formats, Copy as, find (GR-11–GR-14)

| | |
|---|---|
| **Parent** | [Phase 12](phase-12-grid-pro.md) §12.9 |
| **Depends on** | 12b; 12d for "search server-side" |
| **Unblocks** | Phase 13 (extends `Extractor`) |
| **Size** | L |

## Work

- [ ] Column chooser, drag reorder, freeze left columns; header shows type and a comment tooltip; layouts saved per table per profile in `saveslot.db`.
- [ ] Display formats: number grouping and decimals, date/time patterns, timezone (session, local, UTC), binary as hex/base64/text, NULL text, boolean as `true/false` or checkbox.
- [ ] Copy as: TSV, CSV, Markdown, JSON, SQL `INSERT`, SQL `UPDATE` (by identity), `WHERE` clause, `IN (…)` list, on an internal `Extractor` trait.
- [ ] Find in grid (`Ctrl+F` in the `DataGrid` context): loaded rows, highlights, next/prev; "search server-side" escalates to a filter.

## Tests

- Unit: each extractor (snapshot), display formats, find matching.
- UI: layout persistence across reopen.

## Implementation notes

- Core (ADR-043): `column_format` (`ColumnFormat`: grouping/decimals on the decimal text, `strftime` patterns with invalid ones rejected, session/local/UTC zones with the local offset passed in, hex/base64/text binary previews, check-box booleans), `layout` (`ColumnLayout`: order, hidden, frozen, formats by column name; `arrange`, `move_column`), `extract` (`Extractor`, `CopyAs`: TSV, CSV, Markdown, JSON, `INSERT`, `UPDATE` by row identity, `WHERE`, `IN`), `find` (`Needle`, `step`), `filter::search_filter`. `copy::format_sql_in_list` is replaced by the `IN` extractor. Unit, snapshot and property tests.
- Store: migration 5 `column_layouts`; `ColumnLayouts` (`get`/`put`, default layout removes the row).
- Grid (`grid/paged.rs`): columns arranged by the layout; `move_column` re-arranges loaded pages in place; pages arriving in an older order are re-arranged; a changed column set drops pages that cannot be re-arranged and keeps hidden identity columns as extras; frozen columns are `fixed_left`; header tooltip with type, key, NOT NULL and comment; formatted display cells; find matches outlined.
- Data tab (`data_tab/columns.rs`): layout changes saved per table (also after a header drag), Columns dialog, Format dialog, Copy as, find bar (Ctrl/Cmd+F, F3/Shift+F3, Enter/Shift+Enter, Esc) with "Search server-side". Toolbar buttons for Columns and Find; context-menu entries for the rest.
- Tests: UI `column_layouts_are_kept_per_table_across_reopening`, `the_format_dialog_checks_its_input_and_formats_the_column`, `copy_as_sql_uses_the_table_and_row_keys`, `find_steps_through_loaded_matches_and_escalates_to_a_filter` (SQLite, always run); the existing copy test now goes through the extractors.
- Not verified: nothing here has been seen in a real window. Header drag was exercised by calling the delegate's `move_column` (the saved layout after a real drag relies on the table's `MoveColumn` event), dialogs were driven through test hooks, and find was driven by method calls rather than keys. Layout, find and formats are in table data tabs only, not query results.
