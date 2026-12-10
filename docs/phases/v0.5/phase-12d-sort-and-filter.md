# Phase 12d: Sort and filter (GR-2, GR-3)

| | |
|---|---|
| **Parent** | [Phase 12](phase-12-grid-pro.md) §12.4 |
| **Depends on** | 12b, 12c |
| **Unblocks** | 12e (filtered tabs), 12i (find escalates to a filter) |
| **Size** | M |

## Work

- [ ] Visible-window typed cache (from 12b): typed values for rows in view, keyed by (row, col), evicted with pages; built on `saveslot-core::value`.
- [ ] Toggle per grid: server-side (default for tables) or local (default for fully loaded query results).
- [ ] Local sort by typed comparison; local per-column quick filters (contains, equals, range, is null) over typed values.
- [ ] Filter by value menu: `= v`, `<> v`, `IS NULL`, `IS NOT NULL`, `LIKE 'v%'`, `> v`, `< v`, `IN (selected values)`; composes with the existing filter by `AND`. Values are parameterised, never concatenated.
- [ ] Filter bar and `ORDER BY` bar use `saveslot-lang` completion and diagnostics in an expression context scoped to the table.
- [ ] Filter history per table (last 20), stored in `saveslot.db`.

## Tests

- Unit: local sort and filter over typed values; filter-by-value plan generation.
- UI: filter bar completion offers the table's columns; history recall.
