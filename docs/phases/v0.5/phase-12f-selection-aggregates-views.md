# Phase 12f: Range selection, aggregates and views (GR-5–GR-7)

| | |
|---|---|
| **Parent** | [Phase 12](phase-12-grid-pro.md) §12.6 |
| **Depends on** | 12b |
| **Unblocks** | 12h (bulk edit over a range) |
| **Size** | L |

## Work

- [ ] Rectangular range selection in the grid delegate (spike S6: `DataTable` has none): shift-click, drag, keyboard extension, painted in `render_td`.
- [ ] Aggregate panel for the selection: count, count non-null, distinct count, sum, avg, min, max, median; numeric aggregates only on numeric categories; exact decimal arithmetic; computed off the UI thread for large selections.
- [ ] Transposed view; record view (one row as a form with labels and comments, next/prev).
- [ ] Text view: monospaced aligned table with a width limit; copy as is.
- [ ] Tree view: JSON results and JSON columns as expandable trees; arrays and composite types as nodes.

## Tests

- Unit/property: aggregate math (exact on `numeric`), selection model.
- UI: aggregate panel follows selection; transposed and record views.

## Acceptance

Criterion 2: aggregates over 100k selected `numeric` cells equal the server's `sum()`, `avg()`… exactly.
