# Phase 0 spike outcomes

Throwaway code lives in `spikes/` (excluded from the workspace). Environment: Ubuntu, Wayland session, Rust 1.100.1, GPUI Kit 0.12.0
(gpui-pre 0.3.15), PostgreSQL 18.7, CockroachDB v26.4.0.

| # | Topic | Result |
|---|---|---|
| S1 | Text values | **Pass** (PG + CRDB). See [ADR-003](ADR-003-value-transport.md) |
| S2 | Column origin | **Pass**. `table_oid()` + `column_id()` from `prepare()` on both |
| S3 | Bounded fetch | **Pass with a rule:** cursor + `FETCH n`. Stream-and-drop wedges the connection |
| S4 | Cancel | **Pass.** pgwire cancel works on both; `CANCEL QUERY` fallback also works |
| S5 | TLS (rustls) | **Pass** (done in Phase 1): PG `verify-full` with a self-signed CA, secure CRDB with client certs, wrong CA classified. See [ADR-005](ADR-005-connections-and-tls.md) |
| S6 | `DataTable` fitness | **Pass (go)**, with gaps below |
| S7 | Runtime bridge | **Pass** |
| S8 | Editor | **Partially assessed** (API only); visual checks deferred to Phase 4 start |
| S9 | Platforms | **Partial**: Linux/Wayland only. See [ADR-004](ADR-004-msrv-edition-platforms.md) |
| S15 | Charts | **Go**: GPUI Kit charts over downsampled series, SaveSlot scatter/time axis/export. See [ADR-036](ADR-036-charts-and-maps.md) |
| S16 | Maps and geometry | **Go**: `wkb` + `geo-types`, SaveSlot canvas, tiles opt-in. See [ADR-036](ADR-036-charts-and-maps.md) |

## S6 `DataTable` fitness (go)

Spike: `spikes/grid` (`tests/s6.rs` headless harness, `src/bin/live.rs` real window), release build, synthetic data.

- **Scale (headless harness, CPU layout/prepaint, 300 scroll steps each):**
  100k×30 p50 20.2 ms / p95 26.4 ms; 100k×**150** p50 21.2 ms / p95 26.7 ms; **1M**×30 p50 21.1 ms / p95 24.2 ms.
  Frame cost is flat in row count *and* column count: both axes are virtualized (~1.2k cells rendered per frame; the table
  reports `visible_rows_changed` and `visible_columns_changed` ranges). Memory +14–22 MB (delegate holds no row data here).
  The 20 ms figure is the test harness' full render pass and is not a real frame rate.
- **Real window (Wayland, release), continuous programmatic scroll over 100k×30 for 4 s:** 316 frames,
  **p50 12.2 ms, p95 14.0 ms** (≈ 80 fps), worst frame 45 ms (startup). Meets the 60 fps target on the dev machine.
  Not measured on macOS/Windows or on a software renderer.
- **Header content:** `TableDelegate::render_th` is a per-column hook returning any element (name + dimmed type + PK icon: OK).
- **Selection:** row / column / **cell** modes exist (`cell_selectable`, `TableEvent` for select / double-click / right-click).
  **No rectangular multi-cell range selection.** *Fallback:* delegate keeps its own `Range`-based selection from shift-click / drag
  events and paints it in `render_td` (design §9.3).
- **Paging:** `has_more` / `load_more` / `load_more_threshold` / `loading` / `visible_rows_changed` are present: enough to drive
  on-demand paging with placeholder rows.
- **Inline editing:** `render_td` may return any element (so an `Input` can be placed in a cell). Focus / Enter / Esc / Tab behaviour
  was **not exercised**; to be confirmed at the start of Phase 6, with a fallback of an overlay editor positioned over the cell.
- **Other available hooks:** column resize/move/fixed columns, sorting delegate, `context_menu`, `cell_text` for export, `scroll_to_row/col`.

## S7 runtime bridge (pass)

- GPUI `cx.spawn` awaits `SessionHandle` futures backed by an actor on `DriverRuntime` (UI test
  `async_demo_completes_through_driver_runtime`, plus the shell's "Async demo" button).
- Handle futures are executor-agnostic: awaited by a tokio-free executor in `tests/runtime_bridge.rs` and `tests/select_one.rs`
  (a real `select 1` on PG and CRDB), so no "no reactor running" panic.
- Dropping a request mid-flight leaves the actor serving (`dropping_a_request_mid_flight_does_not_poison_the_actor`); a dropped
  superseded GPUI task is covered by the stored `Option<Task<()>>` pattern.
- Cancel from a foreign thread cancels a real `pg_sleep(30)` on PG and CRDB (`tests/cancel.rs`, SQLSTATE 57014, session reusable).
- `DriverRuntime::shutdown(2 s)` returns in under 2.5 s even with a 60 s request in flight; later requests fail with `SessionClosed`.
  The app calls it from `cx.on_app_quit`.
- Not tested: a full app quit under a real window with the runtime busy (only the unit-level shutdown).

## S8 editor (partial)

From the API (not a visual check): `gpui-component`'s input module has a code-editor mode (`code_editor`, language `"sql"` with the
`tree-sitter-sql` feature, compiled and linked in the app), a `DiagnosticSet` (`diagnostics_mut`) usable for the error underline,
and a `cursor_position()` getter. No explicit per-line decoration API was found for "current statement" highlighting. *Fallback:*
selection range or a diagnostic of `Hint` severity. Highlighting quality on `$$` bodies, `::casts`, `E''` strings and CRDB syntax,
and 5k-line performance, **have not been checked** and are the first task of Phase 4.

## S12 model storage and S13 fingerprints (Phase 10, pass)

Results and decisions are in ADR-019. In short: one postcard blob per schema in `saveslot.db` loads the
10k-table model in 59 ms (a normalized objects+columns layout: 102 ms, 164 ms to save); schema fingerprints
(catalog `xmin` aggregates on PostgreSQL, a content hash on CockroachDB, `schema_version` on SQLite) had zero
false negatives over 91, 148 and 146 random DDL operations. The harness stays as a test
(`saveslot-conformance/tests/fingerprint.rs`); the storage measurement is an ignored test
(`saveslot-store/tests/spike_s12_model_storage.rs`). Not measured: CockroachDB at 10k tables.

## S14 editor IDE hooks (Phase 11a, go)

Method: read the source of `gpui-base` 0.12.0 (`src/input/editor`, `src/input/base`) and `gpui-component` 0.12.0
(`src/input/popovers`). **API assessment only**: nothing was run in a window, so rendering quality and performance of each
hook are still unchecked and are the first task of the subphase that uses it (11k).

| Hook | Result | Evidence and plan |
|---|---|---|
| Completion menu, custom items | **Works** | `CompletionProvider::completions` (async, `Task`), `is_completion_trigger`, `resolve_completions`; items are `lsp_types::CompletionItem`; the menu shows `detail` and a documentation side panel. |
| Completion icon by kind | **Missing** | The menu never reads `CompletionItem::kind`. Interim: prefix the `detail` with the kind. Offer upstream a kind icon. |
| Hover popover | **Works** | `HoverProvider::hover`, `show_hover`. |
| Diagnostics (severity, message, code) | **Works** | `DiagnosticSet` with `Diagnostic { severity, message, code, source }`, underline and popover. |
| Inlay hints | **Missing** | No inlay API. `InlineToken` is atomic *editable* text and does not fit. Interim: no hints in 11k first cut, or a SaveSlot overlay painted from layout positions if upstream refuses. |
| Code actions menu | **Works** | `CodeActionProvider::code_actions` / `perform_code_action`, `code_action_menu` popover (Phase 15). |
| Multi-cursor, column selection | **Works** | `AddCursorAbove/Below`, multiple selections with merge, `column_select_start`. |
| Folding ranges | **Works** | `DisplayMap::set_fold_candidates(Vec<FoldRange>)`, `set_folded`, `toggle_fold`, edit adjustment. |
| Programmatic selection | **Works** | `set_selected_range(_with_direction)`: enough for extend/shrink by CST node. |
| Semantic tokens over tree-sitter | **Works** | `DocumentRangeSemanticTokensProvider` (range-based, theme-resolved by type name; modifiers are not styled yet). The legend must use the theme's vocabulary (`keyword`, `string`, …); unresolved-name dimming needs a type name the theme knows, or the diagnostic underline. |
| Go to definition | **Works** | `DefinitionProvider`, hover-underline and Ctrl+Click handling. |

**Go/no-go: go.** Two hooks are missing (completion icon, inlay hints) and neither blocks Phase 15 or the acceptance criteria.
No fallback editor is needed and 11k keeps its size. Follow-ups: ask upstream for a completion-kind icon and inlay hints;
confirm in a real window, at the start of 11k, semantic-token modifiers, the 5k-line SQL buffer, and the `Ctrl+W` bindings not clashing with the app keymap.

## S15 charts (Phase 12a, go with SaveSlot additions)

Harness: `spikes/chart` (`tests/s15.rs`), release build, headless test window 1600×900, GPUI Kit 0.12.0 from the registry
(the vendored fork only changes the window frame). Each chart is fed row indices into a shared buffer, as the app would.
Frame = layout + prepaint + paint on the CPU; not a GPU frame, as for S6.

| n | Line p50 / p95 | Area p50 / p95 | Bar p50 / p95 |
|---|---|---|---|
| 1k | 0.7 / 0.9 ms | 0.7 / 0.8 ms | 1.6 / 1.7 ms |
| 10k | 1.6 / 1.8 ms | 2.0 / 2.2 ms | 4.7 / 4.9 ms |
| 100k | 13.4 / 13.8 ms | 17.9 / 18.4 ms | 35.9 / 39.4 ms |

Static frames, panning (data window shifted every frame) and hovering cost the same: the charts recompute their scales over
all data every frame, and tessellation (cached by `PathCache`) is not the bottleneck. Point lookup is by index (O(n) per frame,
not O(n²)).

| Requirement | Result | Evidence and plan |
|---|---|---|
| Line, area, bar, pie | **Works** | `LineChart`, `AreaChart`, `BarChart`, `PieChart` in `gpui_kit::component::chart` (also candlestick, radar, sankey). |
| Several series | **Partial** | `AreaChart` takes several `y`; `LineChart` and `BarChart` take one. Plan: overlay one `LineChart` per series on shared axes. |
| Scatter | **Missing** | Plan: SaveSlot `Plot` on `gpui-base` primitives. |
| Continuous / date x axis | **Missing** | x is a `ScalePoint` over labels, evenly spaced by index; irregular timestamps would be misplaced. Plan: SaveSlot `Plot` with `ScaleLinear` over epoch values. |
| Hover tooltip | **Works** | Built in, nearest point by index. |
| Legend | **Missing** | Plan: an element above the plot. |
| 100k points at 60 fps | **Only with downsampling** | 13–36 ms per frame at 100k, ≈ 2–5 ms at 10k. Plan: bucket to ~2 points per pixel in `saveslot-core`. |
| Export SVG / PNG | **Missing** | `Window::render_to_image` is test-only and not implemented on Linux. Plan: SaveSlot writes SVG; PNG via `resvg` (already in the build through GPUI). |

Decisions: [ADR-036](ADR-036-charts-and-maps.md). Not measured: a real window, macOS/Windows, the overlaid multi-series cost.

## S16 map rendering and geometry parsing (Phase 12a, go)

Harness: `spikes/geo` (parsing; samples from CockroachDB v26.4 `ST_GeomFromText` output, which is hex EWKB like PostGIS)
and `spikes/chart` (`tests/s16.rs`, canvas painting).

- **Parsing:** `wkb` 0.9.3 read every sample: point with SRID 4326, linestring, polygon with a hole and SRID 3857, geography
  multipoint, `POINT Z`, geometry collection, `POINT EMPTY`; it reports dimensions (`Xy`, `Xyz`) but **exposes no SRID**, read
  from the 9-byte header instead (verified for all samples). `geozero` 0.15 (EWKB → `geo-types`) failed on `POINT EMPTY`.
  `wkt` 0.15 parses plain WKT but rejects the EWKT `SRID=4326;` prefix. All MIT/Apache-2.0, pure Rust.
- **PostGIS:** not checked: the dev and CI PostgreSQL images (`postgres:18`) have no PostGIS. 12m needs a `postgis/postgis`
  service for its fixture.
- **Painting** (1600×900 canvas, 3 px squares, p50 / p95): 10k points as quads 8.5 / 12.1 ms, as one path 2.2 / 3.2 ms;
  100k as quads 151.6 / 172.5 ms, as one path 33.1 / 36.5 ms. One quad per point is out; large sets need a cached path and,
  while the view moves, binning to occupied pixel cells.
- **Tiles:** not spiked (off by default; an HTTP fetch and image cache are 12m work).

Decisions: [ADR-036](ADR-036-charts-and-maps.md).

## S17 COPY on CockroachDB (Phase 13a, go for PostgreSQL; batched INSERT on CockroachDB)

Harness: `spikes/copy` (release build; `tokio-postgres` 0.7.19 plus a minimal simple-query-protocol client in `src/raw.rs`), local
Docker servers on one machine (Ryzen 9 7950X, WSL2): PostgreSQL 18.7, CockroachDB v26.4.2 and v26.3.7 single node, insecure.
Table: `id INT8 PRIMARY KEY, name TEXT, amount NUMERIC(12,2), at TIMESTAMPTZ, tags TEXT[], doc JSONB`, 500k rows,
5,000 rows per CopyData message, best of two runs. INSERT binds every value as `$n::text::<type>`, as SaveSlot does.

| Path | PostgreSQL 18.7 | CockroachDB 26.4.2 | CockroachDB 26.3.7 |
|---|---|---|---|
| `COPY` text, `tokio-postgres` `copy_in` | 635k rows/s | **refused** | **refused** |
| `COPY` csv, `tokio-postgres` `copy_in` | 626k rows/s | **refused** | **refused** |
| `COPY` text, simple protocol | (not run) | 210k rows/s | 201k rows/s |
| `COPY` csv, simple protocol | (not run) | 201k rows/s | 188k rows/s |
| `INSERT`, 100 rows per statement | 112k rows/s | 72k rows/s | 43k rows/s |
| `INSERT`, 1,000 rows per statement | 271k rows/s | 160k rows/s | 117k rows/s |

| Requirement | Result | Evidence and plan |
|---|---|---|
| COPY through `tokio-postgres` | **Works on PG, refused on CRDB** | `copy_in` prepares the statement (extended protocol). CockroachDB answers `XXUUU CopyFrom not supported in extended protocol mode` on both majors, and no session or cluster setting changes that. `tokio-postgres` 0.7.19 has no simple-protocol COPY. |
| COPY through the simple protocol on CRDB | **Works** | 1.3–1.7× the 1,000-row INSERT. Getting it needs a second protocol client (TLS, SCRAM, proxies, SSH tunnel) or a `tokio-postgres` fork. Plan: CockroachDB loads with multi-row INSERT; revisit if `tokio-postgres` gains a simple-protocol `copy_in`. |
| A bad row mid-COPY | **Stops with 22P02** | PG: nothing left. CRDB with `copy_from_atomic_enabled = on` (default): nothing left; `off`: the batches before the bad row stay committed (196,544 of 200,000). Plan: loaders keep the atomic default; row-level error policies (`SkipAndLog`, `WriteRejects`) validate before sending, not by parsing server errors. |
| COPY in an explicit transaction | **Works on both** | `BEGIN; COPY …; ROLLBACK` leaves nothing; two COPYs in one transaction commit together. Plan: "single transaction" and "commit every N rows" are both possible on every path. |
| Cancel mid-COPY | **Works on both** | Cancel request → `57014` within ~0.4–0.6 s of sending (PG 0.6 s, CRDB 0.4 s); the connection is reusable and nothing is left. Plan: `cancel_until_idle` applies unchanged. |
| Large atomic COPY on CRDB | **Works** | 1M rows in 5.0 s, 3M rows (~0.4 GB of CSV) in 14.6 s (26.4) and 16.4 s (26.3) as one atomic COPY; non-atomic 3M took 13.9 s. No transaction size error at this size. |
| Parameter limit for INSERT | **Constraint** | 65,535 bind parameters per statement: rows per statement = min(1,000, 65,535 / columns). |

Decisions: [ADR-049](ADR-049-transfer-pipeline.md). Not measured: TLS, a multi-node cluster, wide rows, `IMPORT INTO`.

## S18 Excel and Parquet (Phase 13a, go; Parquet behind a default-on feature)

Harness: `spikes/formats` (release build, one mode per process; peak RSS is `VmHWM`), same machine as S17. 1M rows of
`id, name, amount, at, flag, note` (a quoted, multi-line, non-ASCII name every 1,000 rows; NULLs every 7th row), plus a merged
group header over the first two columns in Excel. Crates: `rust_xlsxwriter` 0.105.0, `calamine` 0.40.0 (`chrono` feature),
`parquet` / `arrow-array` 60.2.0 (`arrow`, `zstd`, `snap`; no default features).

| Operation | Time | Peak RSS | File |
|---|---|---|---|
| xlsx write, constant-memory worksheet | 3.2 s | 6 MB | 33.7 MB |
| xlsx write, normal worksheet | 4.8 s | 1,138 MB | 35.3 MB |
| xlsx read, `worksheet_range` (whole sheet) | 1.6 s | 469 MB | |
| xlsx read, `worksheet_cells_reader` (streaming) | 1.3 s | 5 MB | |
| Parquet write, 5k-row batches, dictionary + zstd | 0.13 s (10M: 1.2 s) | 26 MB (10M: 31 MB) | 6.4 MB (10M: 64 MB) |
| Parquet read, 5k-row batches | 0.03 s (10M: 0.26 s) | 13 MB (10M: 16 MB) | |

Release binary size added, stripped (baseline binary 0.33 MB): `rust_xlsxwriter` +1.6 MB, `calamine` +0.7 MB,
`parquet` + `arrow` +8.8 MB, all three +10.9 MB.

| Requirement | Result | Evidence and plan |
|---|---|---|
| Excel write, constant memory | **Works** | `add_worksheet_with_constant_memory` (feature `constant_memory`) writes rows in order with flat memory; the normal worksheet holds every cell (1.1 GB at 1M rows). Plan: always the constant-memory worksheet, rows written in order. Excel's limit is 1,048,576 rows per sheet: the export stops there with an error naming the limit (or continues on a new sheet, decided in 13c). |
| Excel typed cells and dates | **Works** | Numbers, booleans, strings and dates (serial number with a date format) round-trip; calamine returns `Data::DateTime` for formatted serials and `as_datetime()` gives the wall-clock time. |
| Excel read, streaming | **Works** | `worksheet_range` loads the whole sheet (469 MB at 1M rows); `worksheet_cells_reader` streams cells with flat memory. Plan: import reads through the cells reader; the preview takes the first rows only. |
| Merged headers | **Works** | `merge_cells_by_sheet_name` reports merged regions; the merged value sits in the first cell, the others are `Empty`. Plan: the wizard's "header row" and "skip rows" options handle group headers; merged regions are shown in the preview. |
| xls and ods | **Not measured** | No sample files on the machine; calamine reads both through the same `Reader` API. 13e tests them with small committed fixtures. |
| Parquet write and read | **Works** | Dictionary encoding and zstd; typed columns (`Int64`, `Utf8`, `Decimal128(12,2)`, `Timestamp(µs, UTC)`, `Boolean`); one row group per 1M rows by default; batch reads with flat memory. |
| Binary size | **Parquet is heavy** | +8.8 MB for Parquet against ~2.3 MB for both Excel crates. Plan: Parquet behind a `parquet` feature of the app, on by default; Excel always built in. |
| Licences | **Allowed** | MIT / Apache-2.0, plus `zstd` / `zstd-sys` and `snap` (BSD-3-Clause, BSD-2-Clause) and `zlib-rs` (Zlib), all in `deny.toml`'s allow list. `zstd-sys` builds the C zstd library with `cc` on every platform; the compression wrappers of 13b need it anyway. |

Decisions: [ADR-049](ADR-049-transfer-pipeline.md). Not measured: macOS/Windows binary sizes, xls/ods, very wide sheets.
