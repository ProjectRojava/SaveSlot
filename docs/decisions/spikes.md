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
| S19 | Diagram canvas | **Go with a limit**: our paint work is about 1 ms; 60 fps not shown, the machine rendered in software |
| S20 | Diagram layout and image export | **Go**: `rust-sugiyama` for positions, SaveSlot edge routing; SVG written by hand, PNG via `resvg` |
| S26 | DDL on PostgreSQL and CockroachDB | **Go**: CockroachDB runs schema changes one statement at a time. See [ADR-059](ADR-059-schema-code-and-runner.md) |
| (ADR-082) | MySQL and MariaDB driver | **Go: `mysql_async`.** `sqlx` lacks `LOAD DATA LOCAL` input, MariaDB `ed25519` and keyless `caching_sha2_password`. Neither takes a caller-supplied stream. See [ADR-082](ADR-082-mysql-driver.md) and `spikes/mysql-driver/RESULTS.md` |
| S24 | `gix` for read-only Git | **Go**: status of 10,000 files in about 10 ms; open repositories with reduced trust. See [S24](#s24-gix-read-only-git-phase-17a-go) |
| S25 | `pldbgapi` for a PL/pgSQL debugger | **Closed, not needed**: [ADR-106](ADR-106-recorded-runs.md) records a run instead. See [S25](#s25-pldbgapi-phase-17a-not-run) |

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

## S26 DDL on PostgreSQL and CockroachDB (Phase 14a, go; CockroachDB runs schema changes one at a time)

Harness `spikes/ddl` (`psql` against both dev containers), PostgreSQL 18.7 and CockroachDB v26.4.2, Ryzen 9 7950X, WSL2, local Docker. S21–S25 are reserved by Phases 15–17.

**Transactions**

- PostgreSQL: `ADD COLUMN`, type changes, unique and check constraints, indexes and views all roll back together; an error at any statement or at `COMMIT` leaves nothing behind.
- PostgreSQL refuses `CREATE INDEX CONCURRENTLY` in a transaction (`25001`). `ALTER TYPE … ADD VALUE` is accepted in one, but using the new value before `COMMIT` fails (`55P04`).
- CockroachDB v26.4 defaults to `autocommit_before_ddl = on`: a DDL statement inside `BEGIN` commits the transaction first. `BEGIN; DROP TABLE t CASCADE; ROLLBACK` **dropped the table**.
- With `autocommit_before_ddl = off`: new tables are created `schema_locked` (the default), and `ALTER` on them inside a transaction fails with `57000`. `schema_locked` can only be changed in a statement of its own, outside a transaction.
- With the lock off, a schema change that fails after `COMMIT` returns `XXA00` ("transaction committed but schema change aborted"). Reproduced with a unique index and a unique constraint over duplicates. A row inserted in the same transaction **stayed committed**.
- Outside a transaction each CockroachDB statement unlocks and relocks the table itself, and a failing one (`23505`) left nothing behind.

**Other findings**

- Column types: `INT` → `BIGINT`, `INT` → `TEXT`, `TEXT` → `INT USING …` and `VARCHAR` changes all worked as single statements on both.
- A new enum value is not usable before `COMMIT` on CockroachDB either (`22023`).
- CockroachDB ignores `CONCURRENTLY` (every index is built online).
- `PARTITION BY RANGE (col) (PARTITION … VALUES FROM … TO …)` is CockroachDB's form; PostgreSQL rejects it. `PRIMARY KEY … USING HASH` adds a hidden virtual shard column.
- Dependents: PostgreSQL lists all of them on a refused `DROP`; CockroachDB names only the first. `DROP … CASCADE` removes chained views on both.
- Routine errors: PostgreSQL reports the line in the body; CockroachDB gives no position for SQL functions, and for PL/pgSQL a source excerpt with a caret in `DETAIL`.
- CockroachDB's catalog differs where compare and drop preview read it: `pg_depend` records view → table and sequence ownership, but not column defaults that use a sequence, column types or foreign keys; its catalog class ids are its own; `pg_sequence` reports `int8` and cache 1 for every sequence; column families appear only in `SHOW CREATE`. `SHOW CREATE ALL TABLES` took 7.3 s with 520 tables, so introspection does not use it.
- Time per statement on CockroachDB: 14 ms (create table) to 340 ms (drop column); on PostgreSQL 1–2 ms. A schema pair of about 20 changes takes about 3 s on CockroachDB, so 1,000 pairs a night is about 50 minutes: affordable, parent criterion 1 stays.

**Decision**

PostgreSQL and SQLite get `Capabilities::TRANSACTIONAL_DDL`. CockroachDB does not: SaveSlot runs its schema changes one statement at a time, says so before running, and treats `XXA00`, `40003` and a lost connection as ambiguous (ADR-059).

## S19 diagram canvas (Phase 14a, go with a limit)

Harness `spikes/diagram` (`src/bin/live.rs`): a real window, release build, 200 table boxes and 400 orthogonal edges on a GPUI
`canvas` element, moving every frame. Ryzen 9 7950X, WSL2 (WSLg), viewport 1536 × 1095.

| Pass | Drawn per frame | Paint callback p50 / p95 | Frame interval p50 / p95 |
|---|---|---|---|
| Everything visible | 200 boxes, 1,200 line segments | 0.5 / 0.9 ms | 18.1 / 48.8 ms |
| Panning at 100 % | 11 boxes, 94 texts, 191 segments | 0.3 / 1.0 ms | 47.5 / 49.0 ms |
| Zoom sweep | 58 boxes, 29 texts, 545 segments | 0.7 / 1.1 ms | 48.0 / 48.8 ms |

- **60 fps was not shown.** The GPU driver failed to load (`ZINK: failed to choose pdev`), so frames were rasterised in software.
  The S6 grid benchmark, which measured 12 ms per frame on this machine in Phase 0, measured 34 ms in the same session.
- Building the frame costs about 1 ms, and hit testing by a linear scan about 1 µs, so culling and a spatial index are not
  the problem to solve.
- **Limit:** 14r re-measures on hardware rendering before it promises a frame rate. **Fallback:** hide column text while
  panning.

## S20 diagram layout and image export (Phase 14a, go)

**Amended by ADR-070 (Phase 14q):** `rust-sugiyama` 0.4.0 loops forever on some small graphs with cycles, so the fallback (an own layered layout) is what ships.

Harness `spikes/diagram` (`src/bin/layout.rs`), the same 200 tables and 400 references, release build.

| Candidate | Time | Result |
|---|---|---|
| `rust-sugiyama` 0.4.0 | 29 ms | 200 placed, no overlapping boxes, 10 separate components, no edge routing; MIT |
| `layout-rs` 0.1.3 | 2.7 s | over the 2 s target |

- **Layout:** `rust-sugiyama` for positions; SaveSlot packs the components and routes the edges. It adds `petgraph` to the
  build. **Fallback:** an own layered layout.
- **Export:** SVG is plain text SaveSlot can write itself. `resvg` (0.45 here; GPUI already builds 0.49, which SaveSlot would use) rasterised a
  4775 × 25933 SVG to a 1508 × 8192 PNG in 556 ms, system fonts loaded; no new rasteriser is needed. Large diagrams need a
  size cap and a message that the image was scaled down.

## S21 PL/pgSQL on CockroachDB (Phase 15a, go; grammar written in 15e)

Harness: `psql` against CockroachDB v26.4.0 (dev container), 17 small functions. Only the constructs CockroachDB accepts were measured; the grammar itself is 15e's work, and S21's questions about PostgreSQL's full grammar are answered there, from the PostgreSQL documentation and the regression `plpgsql` tests, not here.

- **Accepted:** `DECLARE` with defaults, assignment, `IF`, `LOOP`/`EXIT WHEN`, `RAISE`, `RETURN QUERY`, `RETURN NEXT`, exception blocks, cursors (`OPEN`/`FETCH`/`CLOSE`), `DO` blocks, trigger functions with `NEW`.
- **Refused as "unimplemented":** `%TYPE` and `%ROWTYPE`, `FOR … IN <query>`, `PERFORM`, `FOREACH`, `FOUND`, `EXECUTE`, `GET DIAGNOSTICS`, `CASE` statements, and a label-qualified variable (`outer.a`).
- **Decision:** the grammar covers PostgreSQL's constructs. A table of constructs CockroachDB refuses (the list above) feeds the version inspection, reported as "not supported by CockroachDB v26.4" when the connection is CockroachDB. Bodies in dollar quotes and in single quotes both map offsets back to the file (15e property-tests it).

## S22 plan formats (Phase 15a, go; two versions measured)

Harness: `psql` against PostgreSQL 18.7 and CockroachDB v26.4.0; the outputs are committed in `spikes/plans/`. Not measured: PostgreSQL 15 to 17 and 19, CockroachDB's other major, parallel plans, partitions. 15j adds those to the corpus before its parsers are called done; parsers tolerate unknown fields, so the gap is a test gap, not a design one.

| Engine | Form | Result |
|---|---|---|
| PostgreSQL 18 | `EXPLAIN (FORMAT JSON)` | One-element array; `Plan` tree with `Node Type`, `Relation Name`, `Index Name`, `Startup Cost`, `Total Cost`, `Plan Rows`, `Plans` (children). |
| PostgreSQL 18 | `EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON)` | Adds `Actual Rows` (a number with decimals in 18: `296.00`), `Actual Loops`, `Actual Total Time`, `Shared Hit Blocks`, `Planning`, `Execution Time`. |
| PostgreSQL 18 | `EXPLAIN (GENERIC_PLAN, FORMAT JSON)` | Works with `$1` in the statement, no parameter values needed. |
| PostgreSQL 18 | `EXPLAIN ANALYZE` of an `UPDATE` inside `BEGIN … ROLLBACK` | Executes and reports row counts; the rollback leaves the data as it was (checksum before and after equal). |
| CockroachDB 26.4 | `EXPLAIN (VERBOSE)` | Text tree with `•` nodes; `columns`, `estimated row count` (with "missing stats"), `table`, `spans`. |
| CockroachDB 26.4 | `EXPLAIN ANALYZE (VERBOSE)` | Header lines (`planning time`, `execution time`, `rows decoded from KV`, `maximum memory usage`, …), then the tree with `actual row count`, `execution time` and `sql nodes` per node; ends with index recommendations. |
| CockroachDB 26.4 | `EXPLAIN (DISTSQL)` | The tree plus a `Diagram:` URL to an external viewer. |
| CockroachDB 26.4 | `EXPLAIN (DISTSQL, JSON)` | **The diagram data itself** (`processors`, `edges`, `nodeNames`) as one JSON value: 15l draws the DistSQL graph from it and never needs the URL. |
| CockroachDB 26.4 | `EXPLAIN (FORMAT JSON)` | **Syntax error.** CockroachDB has no JSON form for the ordinary plan; the text parser is the only way. |
| CockroachDB 26.4 | `EXPLAIN ANALYZE (DEBUG)` | Produces a statement diagnostics bundle (a download), not a plan: not used. |
| SQLite | `EXPLAIN QUERY PLAN` | Rows of `id`, `parent`, `notused`, `detail`: a tree by `parent`; not run here (the format is stable and the existing driver already runs it). |

Decision: ADR-075. CockroachDB's text format is the one risk: it is indentation-based and changes between majors, so its parser keeps unknown `key: value` lines in `extra`.

## S30 editor hooks (Phase 15a, API reading only; no window)

Method: read `gpui-base` 0.12.0 (`src/input`) like S14. **Nothing was run in a window**: no display was available in this session, so what each hook looks like on screen is still unchecked and is the first task of the subphase that uses it.

| Hook | Result | Plan |
|---|---|---|
| Code actions menu | **Works** | `CodeActionProvider` (`code_actions`, `perform_code_action`) and `ToggleCodeActions`, which the kit binds to `ctrl-.`/`cmd-.` only. 15d registers a provider and binds `alt-enter` to `ToggleCodeActions` in the SQL editor context (plain `alt-enter` is free: the commit binding is `ctrl-alt-enter`). |
| Snippet placeholders, tab stops | **Missing** | No snippet or tab-stop support (`InlineToken` is a different thing). 15i inserts the template with the first placeholder selected, and `Tab` moves to the next placeholder through SaveSlot's own bookkeeping, or inserts plainly. |
| Linked editing | **Missing** | 15g renames through a small dialog with a preview. Multi-cursor exists and may serve later. |
| Blocks under a line | **Missing** | No block decoration API (only inline tokens and diagnostics). 15m cannot be built on the kit as it is: it is dropped from v0.8 unless a window check shows a SaveSlot overlay is practical. |

Upstream asks: snippet placeholders, linked editing, block decorations.

## S31 administration catalogs (Phase 15a, go; two servers, one unprivileged role each)

Harness: `psql` against PostgreSQL 18.7 and CockroachDB v26.4.0, as the superuser and as a role with no privileges. Not measured: other versions, `pg_stat_statements` columns (the extension is not installed in the dev image), `BACKUP`/`RESTORE`/`EXPORT`/`IMPORT INTO` options per major (15r checks them against a running job).

**PostgreSQL**

- `pg_stat_activity`: an unprivileged role sees its own sessions in full and other users' rows with `state`, `query` and most columns **empty** (the query column reads `<insufficient privilege>`). The view must say "some columns are hidden: you need `pg_read_all_stats`", not show blanks.
- `pg_settings` is readable by everyone, but settings that need `pg_read_all_settings` show as unavailable (`setting` null). 19 settings differ from the default in the dev image; "changed from default" is `source <> 'default'`.
- `pg_locks` has `locktype, database, relation, page, tuple, virtualxid, transactionid, classid, objid, objsubid, virtualtransaction, pid, mode, granted, fastpath, waitstart`; the blocking chain comes from `pg_blocking_pids(pid)`.
- `pg_cancel_backend` of a process that is not a backend returns `false` with a warning, not an error; the UI reports "not cancelled" from the result. Cancelling another user's session needs `pg_signal_backend` or being superuser.
- `pg_stat_statements` is available as an extension but is not created or preloaded in the image (`shared_preload_libraries` is empty): the view's "how to enable" message is the normal first state.

**CockroachDB**

- `SHOW CLUSTER SESSIONS` and `SHOW CLUSTER QUERIES` (backed by `crdb_internal.cluster_sessions`: `node_id, session_id, user_name, client_address, application_name, active_queries, last_active_query, session_start, active_query_start, status, pg_backend_pid, …`) work for an unprivileged user **for its own sessions only** (it saw its own row, nothing else); `VIEWACTIVITY` shows all.
- Locks and contention: `crdb_internal.cluster_locks`, `cluster_contention_events`, `transaction_contention_events` exist; blocking chains come from `cluster_locks` (holder and waiter per key). Statement statistics: `crdb_internal.statement_statistics` and `cluster_statement_statistics`.
- `SHOW ALL CLUSTER SETTINGS` has `variable`, `value`, `setting_type`, `default_value`, `description`; an unprivileged user gets an explicit error naming the privileges (`VIEWCLUSTERSETTING`, `MODIFYCLUSTERSETTING`, `MODIFYSQLCLUSTERSETTING`), which the view turns into its "you need" message. Two settings differ from their default in a fresh node.
- `SHOW BACKUPS IN '<uri>'` and `EXPLAIN BACKUP` parse and work against `nodelocal://1/…`.

Decision: every view catches "insufficient privilege" (SQLSTATE `42501`) and the empty-column form and names the privilege (ADR to follow in 15n). CockroachDB queries filter by `session_id`/`node_id`, never by name.

## S23 MySQL and MariaDB text formats (Phase 16a, go; four rules found that the plan did not have)

Harness: `spikes/mysql-driver` (`src/bin/s23.rs`, `mysql_async`) reading one 3-row table (ordinary values, edge values, NULLs; 33 visible columns) from MySQL 8.0.46, 8.4.13, 9.7.4 and MariaDB 10.11.20, 11.8.10, under `SET NAMES utf8mb4` and `time_zone = '+00:00'`, with each server's own `sql_mode`. The five readings are the fixtures in `crates/saveslot-mysql/tests/fixtures/mysql_text/`, checked by `tests/text_formats.rs` that checks them against a live server. Comparison behaviour was measured with `mysql`/`mariadb` on the same five servers. **All five agree on everything below except the JSON rows.**

| Type | Text on the wire | Category and decision |
|---|---|---|
| `TINYINT` … `BIGINT`, `BIGINT UNSIGNED` | decimal; `18446744073709551615` and `-9223372036854775808` exact | Int. The parser must hold a `u64` (a plain `i64` rejects the unsigned maximum). `BOOLEAN` is `TINYINT(1)`: Int, no toggle. |
| `DECIMAL(65,30)` | exact, padded to the scale (`1.500000000000000000000000000000`) | Numeric, kept as text. |
| `FLOAT` | **6 significant digits, lossy**: `1.23456789` → `1.23457`, 16777216 → `16777200`; the text does not cast back to the stored value | Float32. **Read as `CAST(col AS DOUBLE)`** (`1.2345678806304932`, lossless: 7 of 7 edge values return to the same float), **write and compare as `CAST($n AS FLOAT)`**: `float_col = '0.1'` matches nothing because the server compares a `FLOAT` as a double. Without this every float edit is a false conflict and a rounded value could be written back. `typed_param` does the second half now; the select projection is 16g's. |
| `DOUBLE` | shortest round-trip (`0.30000000000000004`) | Float64; a bare string compares correctly. |
| `BIT(n)` | **raw big-endian bytes**, not text (`BIT(64)` 5 → `0000000000000005`) | Int. The driver converts to an unsigned decimal (≤ 64 bits); `bit_col = '5'` and `<=> '5'` then match, while the binary digits `'101'` do **not**, so BIT is shown, edited and compared as decimal, never as `b'101'`. |
| `CHAR`, `VARCHAR`, `TEXT`, `LONGTEXT` | UTF-8 (4-byte included under `utf8mb4`) | Text. **Comparison is case- and trailing-space-insensitive by default**, so the optimistic check compares through `BINARY` (16e, ADR-083). |
| `BINARY(n)` | right-padded with `0x00` to `n` bytes (`ab` → `61620000`) | Bytes, hex form. |
| `VARBINARY`, `BLOB` | raw bytes | Bytes. |
| `ENUM`, `SET` | the label; `SET` is comma separated, the empty set is `''` | Text (the value editor offers the members in 16g). |
| `DATE`, `DATETIME(6)`, `TIMESTAMP(6)` | `2024-02-29 23:59:59.123456`; **`0000-00-00`** and `0000-00-00 00:00:00.000000` arrive as text | Date and Timestamp, falling back to text when the value is not a real date. `TIMESTAMP` is returned in the session zone (UTC). |
| `TIME(3)` | `12:34:56.789`; **beyond 24 h and negative**: `-838:59:59.000` | Time, falling back to text when the hours exceed 23. |
| `YEAR` | `2024`; zero is `0000` | Text (no category fits; the value is four digits). |
| `JSON` | MySQL: canonical text (`{"a": [1, 2.5, null], "b": "x"}`, `2.50` becomes `2.5`). MariaDB: **stored verbatim** (`2.50`) and the wire type is `BLOB` with a text charset, because `JSON` is an alias of `LONGTEXT` | Json by the catalog's data type (`json`), never by the wire type. MariaDB has no `CAST(… AS JSON)`, so a JSON parameter is bound bare on both. |
| Spatial | wire bytes are a 4-byte SRID then WKB | Geometry. Read as `ST_AsText(col)` (`POINT(1.5 -2)`, the same on all five) and write with `ST_GeomFromText($n)` (16g). |
| Generated columns (`VIRTUAL`, `STORED`) | returned with their value | Read-only: not insertable or updatable (16d reads `EXTRA`). |
| `INVISIBLE` columns | **left out of `SELECT *`**; named, they return | The browse planner names its columns when the table has an invisible one (16d records it). |

Facts the tests rest on: with `sql_mode = ''` a zero date can be stored and read; strict modes refuse it on insert. Default `sql_mode` differs between flavours (`ONLY_FULL_GROUP_BY, NO_ZERO_DATE …` on MySQL; `STRICT_TRANS_TABLES, ERROR_FOR_DIVISION_BY_ZERO …` on MariaDB) and the session reads it instead of assuming it. `CAST(x AS CHAR)` gives the same 6-digit float text as the wire, so it is no substitute for the `DOUBLE` read.

## S24 `gix` read-only Git (Phase 17a, go)

Harness: `docs/decisions/spikes/s24` (`gix` 0.90.0, release build) on the repository `make-repo.sh` makes: 10,000 tracked SQL files of about 600 bytes in 100 folders, then 50 modified, 10 deleted, 5 staged, 20 untracked and 100 ignored. AMD Ryzen 7 5800H, ext4 on NVMe, Linux.

| Question | Result |
|---|---|
| Open the repository | 0.4 ms |
| Current branch | under 0.1 ms |
| Status (`HEAD`, index, worktree, untracked) | 10 ms on the first run of a process, 8 ms after; the counts are those of `git status` (15 ms on the same folder) |
| Status after every file's time changed (all hashed again) | 19 ms, then 15 ms: nothing is written to the index, so this cost repeats |
| Blob at `HEAD` for a path | 0.2 ms |
| Ignore rules | 0.15 ms; the ignored and the tracked path are told apart |
| A `git` process | none |

**The page cache was not dropped** (that needs root), so there is no figure for a truly cold disk.

**Found:** with the default (full) trust, status ran the `filter.spike.clean` command from the repository's own `.git/config` for every file it had to read (7.5 s for 100 files, and the command did run). Opened with `gix::sec::Trust::Reduced` the command did not run and the results were the same. SaveSlot must open every repository that way.

Also: 112 crates in the `gix` tree, 59 of them new to `Cargo.lock`. Not checked: `cargo deny`, submodules, `core.fsmonitor`, Windows and macOS.

Decision: **go** for 17e with `gix`, under the rules in [ADR-085](ADR-085-workspaces.md#git-spike-s24-go).

## S25 `pldbgapi` (Phase 17a, not run)

**Closed on 2026-12-27 as not needed:** SaveSlot records a run and replays it ([ADR-106](ADR-106-recorded-runs.md)), without the extension.

The extension is not in the `postgres:18` image the tests use, and installing it needs a download, which was not approved. No debug session was driven, so there is **no go or no-go** for 17l.

To run it, on a test server only:

```bash
docker exec dev-postgres-1 sh -c 'apt-get update && apt-get install -y postgresql-18-pldebugger'
```

then add `plugin_debugger` to `shared_preload_libraries`, restart, and `CREATE EXTENSION pldbgapi`. Check the installed version first: **1.11 or newer** is required. Versions before it let any authenticated role attach to another role's debug session and run SQL as that role, superuser included ([CVE-2026-145349](https://www.enterprisedb.com/docs/security/advisories/cve2026145349/), published 2026-12-08); after upgrading, restart and `ALTER EXTENSION pldbgapi UPDATE` in each database. Which version the package above installs today was not checked; [Debian lists 1.10](https://packages.debian.org/sid/postgresql-18-pldebugger) in search results.

Managed services, from web search only and not verified against each provider's current list: Alibaba Cloud documents the extension for [ApsaraDB RDS](https://alibabacloud.com/help/en/rds/apsaradb-rds-for-postgresql/use-the-pldebugger-extension-to-debug-stored-procedures); older community answers say [Azure](https://learn.microsoft.com/en-us/answers/questions/970966/pldbgapi-query) and [Cloud SQL](https://groups.google.com/g/google-cloud-sql-discuss/c/4rtC913aEBI) do not offer it; nothing was found for Amazon RDS.

## S27 The `duckdb` crate (Phase 19, go; Linux and Windows not measured)

Harness and all results: [`spikes/duckdb`](../../spikes/duckdb/RESULTS.md) (`duckdb` 1.20001.0, DuckDB 2.0.1, macOS arm64, Apple M5).

| Question | Result |
|---|---|
| Build | 2 min 33 s clean (22 minutes of processor time), 1.3 s after a change in our code |
| Size | 49.9 MB stripped, 17.4 MB compressed |
| Interrupt, streaming, Arrow, text for every column | All work; 20 M rows streamed in 42 MB of memory |

Not measured: build time and size on Linux and Windows, CI time, a prebuilt `libduckdb`, `cargo deny`.

Decision: **go**, behind a default-on feature, under the rules in [ADR-109](ADR-109-duckdb-engine.md). Measure the other two platforms in the first CI run that has the dependency.

## S28 DuckDB values and identity (Phase 19, go with rules)

Same harness.

- **Text is lossless** for 30 scalar types, `BLOB` as hex, and `LIST`, `ARRAY`, `STRUCT` and `MAP` (10,000 generated values each). It is **not** for `UNION` and `VARIANT`: a value comes back with another type. Those columns are read-only.
- **`rowid` is not an identity**: it changes on a list update and when the file is reopened.
- **No false duplicate-key error** was found for updates of indexed columns in a transaction. There are false **foreign key** errors: for `UPDATE … RETURNING`, and for updating a list, in a table that another table refers to.
- A **write conflict** rolls back cleanly, so it may be retried.
- `COMMIT` after an error reports success and saves nothing.
- Opening a file twice in one process, or reading it, **drops DuckDB's lock** on it.
- Turning off automatic extension install does **not** stop `INSTALL`; the lock-down in ADR-109 does.
