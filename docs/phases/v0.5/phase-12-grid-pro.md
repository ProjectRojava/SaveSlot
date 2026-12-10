# Phase 12: v0.5 "Grid Pro": data editor and typed values

| | |
|---|---|
| **Milestone** | v0.5.0 |
| **Depends on** | Phase 10 (model: FKs, types), Phase 11 (filter-bar completion, statement origin) |
| **Unblocks** | Phase 13 |
| **Size** | L |
| **Roadmap refs** | [§6.3 Typed values](../../roadmap-v1.md#63-typed-value-layer), [§7.7 GR](../../roadmap-v1.md#77-data-editor-gr), [§7.8 VZ](../../roadmap-v1.md#78-visualization-vz) |
| **Feature IDs** | GR-1–GR-15; VZ-1, VZ-2; RUN-5 |

## Goal

The data grid becomes a professional data editor: typed values behind the text, keyset paging for huge tables, local and server-side sort and filter, foreign-key navigation in both directions, aggregates over selections, transposed/record/text/tree views, rich value editors, bulk editing, editable query results, result comparison, and charts and maps over results.

## In scope

- `Value` typed layer and per-dialect parsers (§6.3)
- Keyset pagination
- Local sort/filter, filter-by-value, filter bar completion
- FK navigation, aggregates, alternative views, value editors, bulk edit, auto-submit mode
- Column layouts, display formats, Copy as, find in grid
- Editable query results (single-table origin)
- Result compare; charts; geo viewer
- Shared diff viewer component (used here for RUN-5, reused by Phase 14)

## Out of scope

- Export/import formats beyond Copy as (Phase 13)
- Test data generation (GR-16, Phase 13)

## Work breakdown

### 12.1 Spikes and decisions

- [ ] **Spike S15: charts.** GPUI Kit chart components: line/bar/area/scatter/pie, 100k points, hover tooltips, axis formatting for dates, export to SVG/PNG. Gaps → a SaveSlot canvas element (`saveslot-app::chart`) using GPUI paths.
- [ ] **Spike S16: map rendering.** Plain coordinate plot on a GPUI canvas (default) and optional slippy-map tiles (XYZ URL template, off by default). WKB/EWKB/WKT parsing with `geo` + `wkb`/`wkt` crates; reprojection only for EPSG:4326 ↔ 3857.
- [ ] **ADR: decimal type.** `rust_decimal` (28 digits) for typed views with `BigInt(&str)` fallback beyond range; never round in a write path.

### 12.2 Typed values (`saveslot-core::value`)

- [ ] `Value<'a>` per roadmap §6.3; `TypeCategory` from the dialect's type catalog (PG `typcategory`, CRDB equivalent, SQLite storage class, later MySQL).
- [ ] Parsers per dialect for text formats set by design §6.5 session settings: booleans, integers, numeric, floats (incl. `NaN`, `Infinity`), bytea hex, uuid, date/time/timestamp(tz) (ISO), interval (chosen IntervalStyle), json/jsonb, arrays (PG array literal grammar incl. nested and quoted elements), ranges, inet/cidr, geometry (EWKB hex).
- [ ] Visible-window cache: typed values computed for rows in view, keyed by (row, col), evicted with pages.
- [ ] Property tests: for every parser, `format(parse(text)) == text` on server-generated samples (integration test fetches 10k random values per type from PG and CRDB).

### 12.3 Paging (GR-1)

- [ ] Keyset paging when the sort is on a row identity (or identity is appended as a tiebreaker): `WHERE (k1, k2) > ($1, $2) ORDER BY k1, k2 LIMIT n`; backward paging with reversed order; "jump to end" via reversed query.
- [ ] Random access by scrollbar drag on keyset: estimate position, show placeholders, fall back to OFFSET for far jumps with a subtle indicator.
- [ ] NULLs in sort keys handled with `IS NULL` branches (dialect-aware `NULLS FIRST/LAST` defaults).

### 12.4 Sort and filter (GR-2, GR-3)

- [ ] ~~Toggle per grid: server-side (default for tables) vs local (default for query results that are fully loaded).~~ Replaced in 12d by fixed modes, ADR-039: tables on the server, query results on the fetched rows.
- [ ] Local sort uses typed comparison; local filter: per-column quick filters (text contains, equals, range, is null) over typed values.
- [ ] Filter by value context menu: `= v`, `<> v`, `IS NULL`, `IS NOT NULL`, `LIKE 'v%'`, `> v`, `< v`, `IN (selected values)`; composes with the existing filter with `AND`.
- [ ] Filter bar and `ORDER BY` bar use `saveslot-lang` completion and diagnostics in an expression context scoped to the table.
- [ ] Filter history per table (last 20).

### 12.5 Foreign-key navigation (GR-4)

- [ ] On an FK cell: "Go to referenced row" (`Ctrl+B`) opens the referenced table filtered to the key (new tab or reuse setting).
- [ ] "Show referencing rows": menu of FKs pointing at this table; opens filtered tab or a **detail split** below the grid that follows the selected row.
- [ ] Virtual FKs (Phase 14) plug into the same lookup.

### 12.6 Aggregates and views (GR-5–GR-7)

- [ ] Aggregate panel for the current selection: count, count non-null, distinct count, sum, avg, min, max, median; numeric aggregates only on numeric categories; computed on typed values off the UI thread for large selections.
- [ ] Transposed view (columns become rows), record view (single-row form with field labels and comments, next/prev).
- [ ] Text view: monospaced aligned table with a width limit; copy as is.
- [ ] Tree view: JSON results and JSON columns as expandable trees; arrays and composite types as nodes.

### 12.7 Value editors (GR-8)

- [ ] Shared `ValueEditor` dialog/side panel chosen by type: JSON (pretty, validate, format, path breadcrumb), XML (pretty, validate well-formedness), long text (word wrap, line count), binary (hex dump with offsets, image preview for PNG/JPEG/GIF/WebP magic bytes, "save to file", "load from file"), arrays (element list editor with add/remove/reorder), date/time (picker + text), enum (dropdown from the model's enum labels), boolean (toggle).
- [ ] Editors write text back into the `ChangeSet` (design §10); the server still validates through casts.

### 12.8 Bulk editing and submit modes (GR-9, GR-10)

- [ ] Set value / NULL / DEFAULT for all selected cells (range selection from Phase 0 S6 outcome).
- [ ] Fill down (`Ctrl+D`), clone row (new insert pre-filled, identity columns cleared or defaulted), delete selected rows.
- [ ] Paste TSV/CSV: into existing rows (updates, aligned to selection), or as new rows (inserts); preview dialog with column mapping when column counts differ.
- [ ] Auto-submit mode: each committed row edit is applied immediately (same planner, one transaction per row); never default on production-tagged sources; status bar shows "Auto-submit".

### 12.9 Columns, formats, copy, find (GR-11–GR-14)

- [ ] Column chooser (hide/show), drag reorder, freeze left columns, header shows type and comment tooltip; layouts saved per table per profile in `saveslot.db`.
- [ ] Display formats: number grouping and decimals, date/time patterns, timezone display (session vs local vs UTC), binary as hex/base64/text, NULL text, boolean as `true/false`/checkbox.
- [ ] Copy as: TSV, CSV, Markdown, JSON, SQL `INSERT`, SQL `UPDATE` (by identity), `WHERE` clause, `IN (…)` list. Built on an internal `Extractor` trait that Phase 13 extends.
- [ ] Find in grid (`Ctrl+F` in the `DataGrid` context): searches loaded rows, highlights matches, next/prev; "search server-side" escalates to a filter.

### 12.10 Editable query results (GR-15)

- [ ] Use column origins (`table_oid`, `column_id`) plus `saveslot-lang` analysis: editable when all result columns come from a single base table (or are read-only computed columns) and the table's identity columns are present.
- [ ] Non-editable results explain why in the banner (multiple tables, aggregates, missing identity).

### 12.11 Compare results (RUN-5) and diff viewer

- [ ] `DiffView` component: two-pane, aligned rows, added/removed/changed coloring, cell-level highlights, navigation between differences; generic over rows of cells (also used for text in Phase 14).
- [ ] Compare two result tabs: match by chosen key columns or by position; summary "12 changed, 3 added, 1 removed".

### 12.12 Charts and maps (VZ-1, VZ-2)

- [ ] Chart tab on any result: type picker, X column, Y series (multiple), group-by series split, aggregation (none/sum/avg/count/min/max), sort; date axis detection; legend; tooltip; export PNG/SVG; chart settings saved with pinned results.
- [ ] Geo tab when a geometry/geography column exists (or lat/lon numeric columns are chosen): points, lines, polygons; selection syncs with grid; tile layer opt-in with configurable URL template and attribution text field.

## Acceptance criteria

1. Scrolling to the end of a 50M-row table with keyset paging stays < 300 ms per page at any depth (OFFSET path would exceed seconds).
2. Aggregates over 100k selected `numeric` cells equal `SELECT sum(), avg()…` computed on the server, exactly.
3. From an `orders` row, Go to referenced customer and back, and the detail split shows a customer's orders following selection.
4. JSON editor round-trips a 5 MB jsonb value; image preview shows a PNG stored in bytea.
5. Paste of 1,000 TSV rows creates 1,000 pending inserts, applied in one transaction with the v0.1 safety model.
6. A `SELECT id, email FROM users WHERE …` result is editable; a join result is not, with a reason.
7. Chart of 100k points pans and hovers at 60 fps; geo tab renders the PostGIS fixture.
8. Typed-value round-trip property tests pass for every type on PG and CRDB.

## Testing

- Unit/property: value parsers, keyset query builder (snapshots), local sort/filter, aggregate math, TSV/CSV paste parsing, origin analysis.
- Integration: keyset paging correctness under concurrent inserts (no skipped or duplicated rows within a page walk with a stable key), FK navigation queries, editable result apply.
- UI: aggregate panel, transposed/record views, value editors, chart configuration persistence.

## Risks

- **Typed parsing cost** on wide results: visible-window caching and lazy parse keep it bounded; benchmark at 100k × 30.
- **Range selection** depends on Phase 0 S6's outcome; if it was built in the delegate, bulk edit and aggregates use that model.
- **Map tiles and privacy:** off by default, explicit URL, documented.

## Definition of done

Acceptance criteria green on PG, CRDB, SQLite; `docs/user/data-editor.md` updated (navigation, aggregates, views, editors, charts, maps).

## Subphases

This phase is too large for one change. It is implemented as the subphases below; each has its own checklist, tests and acceptance. The criteria above are met when all of them are done.

| Subphase | Scope | Depends on | Size |
|---|---|---|---|
| [12a](phase-12a-spikes-and-adrs.md) | Spikes S15 (charts), S16 (maps); ADRs for decimals and keyset paging | Phase 11 | M |
| [12b](phase-12b-typed-values.md) | `saveslot-core::value`: typed values, parsers, visible-window cache | 12a | L |
| [12c](phase-12c-keyset-paging.md) | Keyset paging (GR-1) | 12a | M |
| [12d](phase-12d-sort-and-filter.md) | Local/server sort and filter, filter by value, filter bar (GR-2, GR-3) | 12b, 12c | M |
| [12e](phase-12e-fk-navigation.md) | FK navigation and detail split (GR-4) | 12d | M |
| [12f](phase-12f-selection-aggregates-views.md) | Range selection, aggregates, transposed/record/text/tree views (GR-5–GR-7) | 12b | L |
| [12g](phase-12g-value-editors.md) | Value editors (GR-8) | 12b | L |
| [12h](phase-12h-bulk-edit-and-submit.md) | Bulk edit, paste, auto-submit (GR-9, GR-10) | 12f | M |
| [12i](phase-12i-columns-formats-copy-find.md) | Column layouts, display formats, Copy as, find (GR-11–GR-14) | 12b (12d) | L |
| [12j](phase-12j-editable-query-results.md) | Editable query results (GR-15) | Phase 11 | M |
| [12k](phase-12k-diff-and-compare.md) | `DiffView` and result compare (RUN-5) | Phase 11 | M |
| [12l](phase-12l-charts.md) | Charts (VZ-1) | 12a, 12b | L |
| [12m](phase-12m-geo-viewer.md) | Geo viewer (VZ-2) | 12a, 12b | M |

Suggested order: 12a → 12b, with 12c, 12j and 12k independent of it; then 12d → 12e, 12f → 12h, and 12g, 12i, 12l, 12m in any order. The acceptance criteria that need large fixtures (50M rows, 100k chart points) are measured by benchmark or by hand and reported with the machine, not run in CI.
