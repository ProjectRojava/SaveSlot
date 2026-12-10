# Phase 12f: Range selection, aggregates and views (GR-5–GR-7)

| | |
|---|---|
| **Parent** | [Phase 12](phase-12-grid-pro.md) §12.6 |
| **Depends on** | 12b |
| **Unblocks** | 12h (bulk edit over a range) |
| **Size** | L |

## Work

- [x] Rectangular range selection in the grid delegate (spike S6: `DataTable` has none): shift-click, drag, keyboard extension, painted in `render_td`.
- [x] Aggregate panel for the selection: count, count non-null, distinct count, sum, avg, min, max, median; numeric aggregates only on numeric categories; exact decimal arithmetic; computed off the UI thread for large selections.
- [x] Transposed view; record view (one row as a form with labels and comments, next/prev).
- [x] Text view: monospaced aligned table with a width limit; copy as is.
- [x] Tree view: JSON results and JSON columns as expandable trees; arrays and composite types as nodes.

## Tests

- Unit/property: aggregate math (exact on `numeric`), selection model.
- UI: aggregate panel follows selection; transposed and record views.

## Implementation notes

- `saveslot-core::aggregate::aggregate(engine, cells)` returns `Aggregates` with `Stat::{Exact, Approximate, Null, NotNumeric, Unavailable}`. Rounding rules were measured on PostgreSQL 18 and CockroachDB (2026-12):
  - PostgreSQL `avg(numeric)` uses `select_div_scale`: at least 16 significant digits, never below the sum's scale; ties go away from zero.
  - CockroachDB `avg(decimal)` gives 20 significant digits, ties away from zero, printed in GDA form (`1.6666666666666666667E-8`, `5E-8`, `6.17…E+22`). The average of zeros keeps the sum's scale (`0`, `0.00`) where PostgreSQL prints 20 zeros.
  - `rust_decimal` drops the scale when adding zero, so `checked_sum` restores the largest input scale.
  - Distinct counts compare numbers by value (`10` = `10.0`).
- App: `grid/aggregates.rs` (`AggregatePanel`: hashes its input to skip repeats; more than 5,000 cells are computed with `background_spawn`), `grid/selection.rs` (results), drag extends ranges in both grids, Shift+arrows and range Copy in query results. A table range that reaches unloaded rows shows "not loaded yet" rather than partial figures.
- Tests: unit and property tests in `aggregate` (server-recorded cases, order independence, exact sum); conformance `aggregates.rs` (100,000 `numeric` cells on PG, CRDB and SQLite against `count`/`count(DISTINCT)`/`sum`/`avg`/`min`/`max`); UI `the_aggregate_panel_follows_a_result_range_and_matches_the_server`, `the_aggregate_panel_sums_a_table_range_exactly_and_hides_for_one_cell`.
- Views: `saveslot-core::views` (`transpose`, `text_table` with a 60-character column limit and `NULL`/`↵` markers, `row_tree`/`value_tree`/`json_tree`/`record_fields`). JSON is read by a parser of its own so numbers keep their text and keys their order; nesting beyond 128 levels shows as text. Composite values are recognised only in columns of unknown type (`Scalar::Other`) written as `(…)`, fields labelled by position, since the text protocol carries no field names. App: `grid/views.rs` (`AltView` over a `ViewRows` snapshot; tree lines flattened on toggle and drawn with `uniform_list`; text in a read-only `Editor`; transposed rows as a text-typed `ResultSetDelegate`, at most 200 rows). The switcher sits in the footer of tables and results. A snapshot is the selected rows (more than one row) or the rows on screen (tables) / all rows (results); it is not refreshed while the view is open.
- More tests: `views::tests` and `views::tests::props`; UI `result_views_transpose_step_records_print_text_and_expand_trees`, `the_record_view_shows_the_focused_row_with_column_comments`.
- Not verified: drag selection, the panel and the four views have not been seen in a real window. The tests set the range through the delegate, not with the mouse, and call the views' methods instead of clicking.

## Acceptance

Criterion 2: aggregates over 100k selected `numeric` cells equal the server's `sum()`, `avg()`… exactly.
