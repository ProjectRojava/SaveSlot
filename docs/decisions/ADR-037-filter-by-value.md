# ADR-037: Filter by value is structured and parameterised, alongside the free-text filter

- **Status:** Accepted (Phase 12d). Extends ADR-003 (values travel as text) to the grid's filters.

## Context

A table's filter is free SQL text typed by the user (`PageRequest::filter`, wrapped in parentheses in every statement built from the grid). Phase 12d adds **filter by value**: from a cell's menu, `= v`, `<> v`, `< v`, `> v`, `IS NULL`, `IS NOT NULL`, `LIKE 'v%'` and `IN (selected values)`, ANDed with that filter. The values come from cells, which are server data; splicing them into the filter text (even through `quote_literal`) would make the filter text the carrier of data and break the rule that values are bound, never concatenated.

The grid's filter reaches four statements: the page query, the keyset page (ADR-035), the exact count and the table export. Before 12d only the first two took parameters; the count and the export stream ran plain SQL.

Some types have no usable value comparison on the server: `json`, `xml` and the geometric types have no `=` (or no `<`), and PostGIS `geometry =` compares bounding boxes.

## Decision

1. **Structured conditions.** `saveslot_core::ValueFilter { column, type_name, op, values }` lives next to the free-text filter (`PageRequest::value_filters`), not inside it. The free-text filter stays exactly what the user typed; the conditions are shown as removable chips.
2. **Bound as text.** Each value is a parameter, cast in SQL like every other value (`"_t"."c" = $n::text::<type>`; SQLite binds the text and lets affinity convert). Parameters are numbered after the conditions in statement order: filter conditions first, then keyset boundaries, then `LIMIT`/`OFFSET`. `LIKE` escapes `\`, `%`, `_` in the value and spells out `ESCAPE '\'` (SQLite has no default escape).
3. **Typed where possible, text where not.** Comparisons are on the typed column so an index can serve them. For `json`, `xml`, geometric types and PostGIS types the column's text (`text_expr`, the same text the grid shows) is compared with the cell's text, which is exact for a value taken from that cell.
4. **Every statement takes them.** `build_page_query`, `build_keyset_query`, `build_count_query` and `build_export_query` all render the same conditions and return `PageQuery { sql, params }`. The export stream (`SessionHandle::stream`, both engines) and the export job carry the parameters.
5. **Same lifecycle as the text filter.** Changing the conditions reloads like a filter change: the old rows and the old conditions stay until the first page of the new request arrives (an invalid comparison keeps the previous rows and shows the server's error).

## Consequences

- Filter-by-value can never inject SQL, whatever the cell holds.
- `<>` follows SQL: rows where the column is NULL do not match. The menu offers `IS NULL` separately.
- Filter history (12d) stores the free-text filter only; value conditions are per tab.
- The conformance suite runs the same conditions through page, keyset page, count and export on PostgreSQL, CockroachDB and SQLite (`tests/value_filter.rs`).
