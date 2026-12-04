# Phase 3: Table Data Viewer

| | |
|---|---|
| **Depends on** | Phase 2 |
| **Unblocks** | Phase 6 (editing), Phase 7 (export) |
| **Can run in parallel with** | Phase 4, Phase 5 |
| **Size** | L. It was XL with a hand-built grid; GPUI Kit's `DataTable` removes most of that work. It goes back to XL if spike S6 forced a custom grid |
| **Design refs** | [§7.2 Value representation](../../design.md#72-value-representation-text-protocol-first), [§9 Table data viewer](../../design.md#9-table-data-viewer), [§9.3 Grid](../../design.md#93-grid-gpui-kit-datatable--saveslot-delegates), [§14 Performance](../../design.md#14-performance-targets-beta) |

## Goal

Opening a table shows its rows in a fast, virtualized grid built on GPUI Kit's `DataTable`. The user can scroll through large tables, sort, filter with a SQL expression, see NULL vs. empty clearly, inspect long values, and copy cells or ranges. The delegates and cell rendering built here are reused for SQL results (Phase 4), structure lists (Phase 5), and editing (Phase 6).

## In scope

- `fetch_page` in the driver, with page query generation
- `ResultSet` / `Cell` / `ColumnMeta` model, filled from the text protocol
- `PagedTableDelegate` and `ResultSetDelegate` (`TableDelegate` impls) and shared cell rendering
- Workarounds for any `DataTable` gaps found in spike S6 (wide tables, header content, range selection)
- Data tab: toolbar (filter, refresh, count), paging window, status line
- Cell inspector dialog
- Copy (cell, range as TSV, with headers)
- Display formatting by type

## Out of scope

- Editing (Phase 6). Cell rendering takes an edit-state input from the start so editing is additive.
- Export (Phase 7)
- Keyset pagination (post-0.1)
- Column hiding UI (post-0.1; `DataTable` already supports movable columns, which is enough for beta)

## Work breakdown

### 3.1 Apply the S6 outcome (first days)

- [ ] Re-read the Phase 0 S6 write-up and ADR-002. For each `DataTable` gap, implement the chosen fallback before building features on top:
  - **Wide tables (100+ columns)** if columns are not virtualized: cap the rendered columns to the visible horizontal range inside `render_td` (cheap placeholder for off-screen cells), or contribute column virtualization upstream.
  - **Header content** if there's no header hook: put the type name and PK marker into the column title (e.g. `id · bigint 🔑`) or a tooltip.
  - **Range selection** if missing: track an anchor + focus cell in the delegate from `SelectCell` events with Shift, and draw the range highlight in `render_td`.
- [ ] Record the final grid approach as ADR-005.

### 3.2 Driver: paging

- [ ] `PageRequest { table: ObjectRef, columns: Vec<ColumnName>, order: Vec<(ColumnName, Dir)>, filter: Option<String>, limit, offset }`.
- [ ] Query builder in `saveslot-core` (pure, snapshot-tested): quoted identifiers, the filter wrapped as `WHERE (<filter>)`, the default order = PK columns (fetched via a lightweight `primary_key(table)` introspection call, since the full structure arrives in Phase 5), and `LIMIT`/`OFFSET` as bound parameters.
- [ ] For CRDB, hidden columns are excluded from `columns` unless "show hidden" is on. Expand to an explicit column list instead of `*`.
- [ ] `fetch_page` returns `ResultSet` with `ColumnMeta` (type OID → type name via a cached `pg_type` lookup; `format_type` for typmods if needed).
- [ ] The metadata session serves page fetches. A slow page fetch must not block the tree, so use a dedicated per-tab "data session" if measurements show contention. Decide and document.

### 3.3 `PagedTableDelegate` and the paging window

- [ ] State: `request: PageRequest`, `pages: BTreeMap<PageIdx, Arc<ResultSet>>`, `total_estimate`, `exact_count: Option<i64>`, and `loading: HashMap<PageIdx, Task<()>>`.
- [ ] Page size is 500 (from settings). Use `visible_rows_changed(range, …)` to prefetch ±1 page and evict pages beyond ±5 (configurable). `render_td` for rows not yet loaded draws a placeholder (dimmed bar).
- [ ] `rows_count` is the estimate until the end is reached (a short page), then the exact count. If the estimate is unknown, use `has_more` / `load_more` (append mode) instead.
- [ ] Page loads run as `cx.spawn` tasks stored in `loading`. Changing the sort or filter clears `pages` and drops all tasks, so stale responses never apply (design §6.1).
- [ ] `perform_sort(col, ColumnSort, …)` updates `request.order` and reloads. Multi-column sort (Shift-click) is used if `DataTable` supports it; otherwise single-column for beta, with a note in the backlog.
- [ ] `fit_column` measures the header + loaded sample for auto-width, clamped to [60, 400] px. Restore widths per table from `state.json`, and persist them on `TableEvent::ColumnWidthsChanged`.
- [ ] `loading()` returns true while the first page loads, so the table shows its own loading state.
- [ ] Status line under the table: `≈ 12,431 rows · showing 1,501–2,000 · 38 ms` + a **Count exact** button (cancellable `SELECT count(*) … WHERE (<filter>)`).

### 3.4 `ResultSetDelegate`

- [ ] Same cell rendering as the paged delegate, but over a single in-memory `Arc<ResultSet>`. Sorting is client-side by text (with numeric-aware compare for numeric types), and a "truncated" footer shows when the result was capped.
- [ ] It is used by Phase 4 (query results) and Phase 5 (structure tables).

### 3.5 Grid behavior

- [ ] Cell selection mode (`TableState::cell_selectable`), plus a row-number column fixed left (`ColumnFixed::Left`) for orientation.
- [ ] Keyboard in the `DataGrid` key context: arrows, Shift+arrows (range, per 3.1), PgUp/PgDn, Home/End, `Enter` = `InspectCell`, `Ctrl+C` = `CopySelection`, `Ctrl+Shift+C` = `CopyWithHeaders`.
- [ ] `context_menu(row, menu, …)`: Copy, Copy with headers, Copy as CSV / JSON / SQL `IN (…)` list, Inspect cell, Show hidden columns (CRDB). It is filled with action-bound items, so shortcuts show.
- [ ] `cell_label` / `row_label`: column name + value (or "NULL") for screen readers.
- [ ] One `render_cell(cell, column_meta, edit_state)` function shared by both delegates. `edit_state` is always `Normal` in this phase; Phase 6 adds Modified / Inserted / Deleted / Error styling.

### 3.6 Display formatting

- [ ] `NULL` → dimmed italic badge; `''` → empty cell. They must be visually distinct.
- [ ] Numeric types right-aligned. Booleans shown as `true`/`false` (or ✓/✗ if it reads better; decide here).
- [ ] Long text: single line, newlines shown as `⏎`, truncated with an ellipsis at the column width. Build the display string once per cell when the page arrives, not on every render.
- [ ] `bytea`: `\x0a1b…` + size (`[1.2 KB]`).
- [ ] `json`/`jsonb`: compact, single-line in the grid.
- [ ] Timestamps: as returned (ISO via `DateStyle`). Decide Q2 (IntervalStyle) here with real samples and update design §6.5.
- [ ] Arrays, ranges, and unknown types: raw text.

### 3.7 Cell inspector

- [ ] A dialog (`window.open_dialog`) or right-side resizable panel with the column name + type, the full value in a read-only GPUI Kit `Editor`, and the char/byte length. It opens on `TableEvent::DoubleClickedCell` or `Enter`.
- [ ] Views (`Tabs`): **Text**, **JSON** (pretty-printed via `serde_json` with `.language("json")` highlighting; shown only if it parses), and **Hex** (bytea).
- [ ] Copy-value button.
- [ ] Phase 6 makes it editable.

### 3.8 Copy

- [ ] `CopySelection` copies as TSV (with escaping for tabs and newlines) via `cx.write_to_clipboard`. `CopyWithHeaders` includes headers.
- [ ] Copy as CSV, as SQL `IN (...)` list (single column), and as JSON.
- [ ] NULL copies as an empty string in TSV/CSV (configurable later) and as `null` in JSON.

### 3.9 Filter bar

- [ ] A GPUI Kit `Input` with placeholder `WHERE …`. Enter applies; Esc reverts.
- [ ] The filter error (SQLSTATE + message) shows inline under the bar without clearing the previous results.
- [ ] Recent filters per table (last 10) in a dropdown (`Button::dropdown_menu` or `Combobox`).

## Acceptance criteria

1. Open a 1M-row fixture table on PG and CRDB: the first page appears in < 300 ms (local) + the estimate. Scrolling to the middle loads the needed pages without freezing the UI.
2. Scroll performance meets design §14 (60 fps target at 100k loaded rows × 30 columns), measured with a frame-time log in release builds. A 150-column table scrolls horizontally without hitches.
3. Sorting by a non-indexed column on 1M rows shows a spinner with Cancel, and Cancel works.
4. Filter `email is null` shows only NULL-email rows. An invalid filter shows a readable error and keeps the old results.
5. NULL and empty string are visually distinct. Bytea, json, arrays, intervals, and timestamptz render per §3.6.
6. Copying a 3×4 range and pasting into a spreadsheet produces correct cells, including values with tabs/newlines.
7. CRDB table without a PK: `rowid` is hidden by default and visible after "Show hidden columns".
8. Column widths persist across app restarts.

## Testing

- Unit (snapshot): page query builder for {sort none/single/multi} × {filter none/some} × {PK none/single/composite} × {hidden columns}.
- Unit: TSV/CSV/JSON copy escaping, display formatters per type, paging window math (prefetch/evict), range selection math.
- UI (GPUI test harness): delegate with a fake session — scroll → page requests issued, sort change → stale task dropped, copy action → clipboard content.
- Integration: `fetch_page` across all fixture types on both DBs, comparing text output to golden files (`tests/golden/{pg,crdb}/types.txt`).
- Performance: `examples/grid_bench.rs` opens the table with synthetic 100k × 30 and 10k × 150 data, logs frame times, and is run manually before merging.

## Risks

- **`DataTable` gaps or performance** (R2): addressed in Phase 0 S6 and §3.1. If upstream fixes are needed, contribute them and pin to the release that includes them.
- **GPUI Kit API change mid-phase** (R1): stay on the version pinned in ADR-002 until the phase ends.
- **OFFSET cost on huge tables** (deep pages get slow, especially CRDB): acceptable for beta. Document it, and track keyset paging as the first post-0.1 performance item.
- **Render cost per cell**: keep `render_td` cheap. Precompute display strings and styles per page, and use `SharedString` from `Arc<str>` without copying.

## Definition of done

The acceptance criteria pass, ADR-005 (grid approach) is recorded, both delegates and `render_cell` are documented in `saveslot-app/src/grid/mod.rs`, and golden-file type tests are green on both DBs.
