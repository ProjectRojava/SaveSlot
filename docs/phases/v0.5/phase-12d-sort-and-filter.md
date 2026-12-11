# Phase 12d: Sort and filter (GR-2, GR-3)

| | |
|---|---|
| **Parent** | [Phase 12](phase-12-grid-pro.md) §12.4 |
| **Depends on** | 12b, 12c |
| **Unblocks** | 12e (filtered tabs), 12i (find escalates to a filter) |
| **Size** | M |

## Work

- [ ] ~~Visible-window typed cache (from 12b)~~ not built in 12d, see implementation notes (measured): typed values for rows in view, keyed by (row, col), evicted with pages; built on `saveslot-core::value`.
- [x] ~~Toggle per grid~~ replaced by fixed modes (ADR-039): tables always sort and filter on the server, query results always on the fetched rows.
- [x] Local sort by typed comparison; local per-column quick filters (contains, equals, range, is null) over typed values.
- [x] Filter by value menu: `= v`, `<> v`, `IS NULL`, `IS NOT NULL`, `LIKE 'v%'`, `> v`, `< v`, `IN (selected values)`; composes with the existing filter by `AND`. Values are parameterised, never concatenated.
- [x] Filter bar and `ORDER BY` bar use `saveslot-lang` completion and diagnostics in an expression context scoped to the table.
- [x] Filter history per table (last 20), stored in `saveslot.db`.

## Tests

- Unit: local sort and filter over typed values; filter-by-value plan generation.
- UI: filter bar completion offers the table's columns; history recall.

## Implementation notes

- `saveslot-core::value::compare`: `compare_cells(engine, category, a, b)` (NULLs last), over the 12b parsers. Per-column quick filters are not built yet. Text compares by code point (no collation on the client). Engine differences, found by `typed_values::local_typed_order_agrees_with_the_server_order`: CockroachDB sorts float `NaN` first and `inet` by prefix length before the address. CockroachDB orders some mixed-sign intervals (`-8 mons -33 days +416:00:37` before `-6 mons -55 days -498:28:03`) by an internal normalisation not modelled here; the client uses PostgreSQL's span order, and that case is excluded from the check.
- Filter by value (ADR-037): `saveslot-core::filter::{ValueFilter, ValueOp}`; `PageRequest::value_filters`; `build_page_query`/`build_keyset_query`/`build_count_query`/`build_export_query` render them as bound parameters numbered before LIMIT/OFFSET and keyset bounds; `json`, `xml`, geometric and PostGIS types compare as text. `SessionHandle::stream` and `ExportJob`/`ExportRequest` carry parameters. Tables: menu items + chips in `DataTab` (through `guard_pending`), staged like the text filter (`PagedTableDelegate::set_value_filters`). Query results: the same items evaluated locally (`ValueFilter::matches`, typed), chips above the grid. The vendored context menu cannot build submenus from a table delegate, so the items are a flat group. Tests: `filter::tests`, conformance `value_filter.rs` (all operators × page/keyset/count/export × 3 engines), UI `filter_by_value_from_cells_narrows_rows_and_count_and_clears` and `result_rows_filter_by_value_locally_with_typed_comparison`.
- Local sort of query results uses `compare_cells` (typed); `display::compare_values` is removed. Partly covers the "local sort" item; per-column quick filters (contains, range) and the local/server toggle are not built yet, so those items stay open.
- Filter history: `saveslot.db` migration 4 (`filter_history`, keyed by `profile/db/schema.table`), `saveslot-store::FilterHistory` (last 20, a repeat moves to the top, trimmed by rank). The UI state file's `recent_filters` is imported once at startup and no longer written (`skip_serializing`). `DataTab` reads the list when the table opens and refreshes it after each applied filter, so rendering never touches the store.
- Filter and `ORDER BY` bars: `saveslot-lang::FilterContext` with `Clause::{Where, OrderBy}` analyses `SELECT * FROM "schema"."table" WHERE|ORDER BY <text>` and maps completion and diagnostic ranges back into the bar's text; `unknown-relation` (table not in the model yet) is dropped. In the app, `data_tab/filter_suggest.rs` is a list delegate behind `Input::list` (the kit's `<input list>` popup): it reads the newest model from `ProfileConnections` on each search, offers completions only for a word being typed, and hides a problem that ends at the caret. Problems are advisory and never block apply. The `ORDER BY` text is parsed by `saveslot-core::order_text::parse_order` into `(column, Dir)` pairs, since keyset paging seeks on sort columns (ADR-035); expressions and `NULLS FIRST/LAST` are refused. Header sorts are mirrored into the bar by observing the grid. Tests: `filters::tests` (store), `filter::tests` (lang), `order_text::tests` (core), UI `the_filter_bar_completes_columns_and_flags_unknown_ones` and `the_order_by_bar_follows_header_sorts_and_applies_typed_columns`.
- Quick filters: `ValueOp::{AtLeast, AtMost, Contains}` (`Contains` is `lower(text) LIKE lower('%v%') ESCAPE '\'`, since SQLite has no `ILIKE`; SQLite's `lower()` folds ASCII only, while local matching folds Unicode). `grid/quick_filter.rs` (`QuickFilterBar`, pure `quick_filters()` builder) opens from **Quick filter on this column…** (`QuickFilterColumn`). Tables add its conditions to the value filters, so they run on the server through `guard_pending`; results add them with `ResultSetDelegate::add_value_filters`, evaluated locally. A range is two conditions (`≥`, `≤`) and shows as two chips. Tests: `quick_filter::tests`, conformance `value_filter.rs`, UI `quick_filters_on_a_table_run_on_the_server_and_show_as_chips` (PG and CRDB) and `quick_filters_on_results_run_locally_with_typed_ranges_and_contains`.
- Visible-window typed cache: not built. Measured on 100k numeric cells (release): typed sort 0.47 s parsing at every comparison, 0.37 s parsing once (text sort: 0.04 s). Parsing is about 20% of the cost; the rest is the exact numeric comparison. Tables sort on the server, so the cache would only serve local work; revisit when 12f's aggregates need typed values per selection.
- No local/server toggle (ADR-039, decided with the user): local on a table would cover only the loaded pages; server on results would re-run the statement, repeating any side effects. Tables are server-only, results local-only.
- Seen in passing, not changed: clicking a recent-filter chip applies it without the pending-changes guard (`DataTab` render, pre-existing).

