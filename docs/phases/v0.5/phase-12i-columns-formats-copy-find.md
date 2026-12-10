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
