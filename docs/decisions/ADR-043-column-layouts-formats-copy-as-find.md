# ADR-043: Column layouts and display formats are per table, by column name; "Copy as" goes through an `Extractor`; find searches loaded rows and escalates to a filter

- **Status:** Accepted (Phase 12i). Builds on ADR-009 (row identity), ADR-035 (keyset paging), ADR-037 (filter by value).

## Context

Phase 12i lets users arrange the data grid's columns (order, hidden, frozen), choose display formats, copy the selection in more formats (Markdown and SQL statements among them) and find text in the grid. Questions:

1. Where layouts live and how they survive schema changes.
2. Whether formats may touch the values that are copied, edited and applied.
3. How reordering interacts with pages already loaded and pages still in flight (row keys are read by position).
4. How SQL is produced for "Copy as" and for "search server-side" without the UI building SQL from user data.
5. How "local time" is known without I/O in `saveslot-core`.

## Decision

- **Layout model** (`saveslot_core::ColumnLayout`): display order, hidden set, number of frozen leading columns and per-column `ColumnFormat`, all keyed by **column name**. Unknown names are ignored, new columns are shown after the ordered ones, and hiding every column shows them all. Stored as JSON per table key (`profile/db/schema.table`) in `saveslot.db` (`column_layouts`, migration 5); the default layout removes the row; unreadable JSON is treated as no layout. Column widths stay in the UI state file as before.
- **Reordering in place:** a header drag re-arranges the loaded pages' columns (and display cells) by name instead of reloading. A page arriving in an older order is re-arranged on arrival. When the set of shown columns changes, pages that cannot be re-arranged (a newly shown column) are dropped until the reload brings them back, and hidden row-identity columns are kept as trailing extras, so a row is never keyed from the wrong position.
- **Formats are display-only:** `ColumnFormat::apply` turns the stored text into display text (numbers with grouping/rounding on the decimal string, no floating point; `strftime` patterns via chrono with invalid patterns rejected; base64/text previews of the first bytes; check-box glyphs). Copy, edit, find and apply always use the stored value. Anything a format cannot parse is shown as stored. NULL text stays the existing global setting.
- **Local time:** `saveslot-core` takes the local offset as a function argument; the app supplies `chrono::Local` (the `clock` feature is enabled for `saveslot-app` only), so DST is right per instant and core stays free of system calls.
- **"Copy as"** goes through `saveslot_core::extract::Extractor` (TSV, CSV, Markdown, JSON, `INSERT`, `UPDATE` by row identity, `WHERE`, `IN (…)`), chosen by the `CopyAs` enum. SQL values are literals from `Dialect::literal` (numbers and booleans bare, everything else quoted, `NaN`/`Infinity` quoted), identifiers from `quote_ident`. `UPDATE` uses the table description's row identity and refuses new rows. The text is for the clipboard; SaveSlot never runs it. Phase 13 adds extractors for exports.
- **Find in grid** matches the loaded rows' values (pending edits included), ignoring case; NULL never matches. **Search server-side** builds a free-text filter in core (`filter::search_filter`: `lower(<col as text>) LIKE lower(<literal>) ESCAPE '\'` ORed over the shown columns, wildcards escaped) and puts it in the filter bar, ANDed with the applied filter, where the user sees and can edit it. It goes through the normal filter path, including the pending-changes guard.

## Consequences

- Layouts follow a table across sessions and survive added, dropped and reordered columns.
- A format can never change data; the cost is that find matches stored text (`1234567.891`), not the displayed `1,234,567.89`.
- "Search server-side" is plain SQL text in the filter bar, not a parameterised chip: the term is a quoted literal. That trades parameters for visibility and editability.
- Layouts, formats and find are in table data tabs; query result grids keep their existing copy formats.
