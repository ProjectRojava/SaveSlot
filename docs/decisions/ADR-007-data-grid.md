# ADR-007: Data grid (Phase 3)

- **Status:** Accepted. (The phase plan calls this "ADR-005"; that number was already taken by the connections ADR.)

## Grid approach

GPUI Kit's `DataTable`, driven by two `TableDelegate`s in `saveslot-app/src/grid` (documented in `grid/mod.rs`). The Phase 0 S6 gaps were
handled as follows:

| S6 gap | Result |
|---|---|
| Wide tables | Not needed: both axes are virtualised (`visible_columns_changed`). A 10k × 150 window scrolled at p50 11 ms / p95 15 ms (release, `spikes/grid`, `cargo run --release --bin live -- 10000 150`); 100k × 30 at p50 12 ms / p95 20 ms |
| Header content | `render_th` hook: key icon + name + dimmed type |
| Range selection | Not in `DataTable`. The delegate keeps an anchor + focus cell (`CellRange`, `saveslot-core::copy`), extends it on Shift+click (`render_td` mouse-down) and Shift+arrows (`ExtendUp/Down/Left/Right`), and paints the range itself |
| Multi-column sort | `perform_sort` is per column; Shift-click multi-sort is not offered, so sorting is single column for 0.1 (the query builder supports several) |

Cells are built once per page (`GridCell { text: SharedString, … }`); `render_td` only draws. A shared `render_cell(cell, EditState, in_range)` is
used by both delegates; `EditState` only has `Normal` until Phase 6.

## Paging

- 500-row pages, prefetch ±1, evict beyond ±5 (`saveslot-core::paging`, unit-tested). `rows_count` is the estimate until a short page shows the end,
  then the exact end; with an unknown/underestimated size one more page stays scrollable.
- **Staged requests:** a sort/filter/refresh bumps a generation, drops every in-flight task and fetches page 0 of the *new* request while the old
  rows stay on screen. Only a successful page 0 replaces them, so a bad filter shows its error inline and keeps the previous results; late responses of
  superseded requests are ignored. Cancel drops the tasks and issues a server-side cancel.
- **Data session:** each table tab opens its own dedicated session (counted in the status bar, closed with the tab) so a slow sort never blocks tree loads.
  The session is shared by that tab's page loads and its exact `count(*)`.
- **Page query:** every column is selected as `"col"::text AS "col"`, `FROM schema.table AS "_t"`, `ORDER BY "_t"."col"`, `LIMIT/OFFSET` bound as parameters.
  **Bug found by the test suite:** a bare `ORDER BY "id"` resolves to the `::text` *output* column and sorts numbers lexicographically; qualifying with the table
  alias fixes it (unit + integration tests assert numeric order across a 1M-row table on both servers).
- Default order is the primary key (`primary_key`, composite keys in key order). CockroachDB's hidden `rowid` is that key for PK-less tables, so paging is stable
  there; on PostgreSQL a table without a PK has no `ORDER BY` and `OFFSET` paging is not guaranteed stable (document in the UI later).
- Deep `OFFSET` gets slower on huge tables (especially CockroachDB); keyset paging is the first post-0.1 performance item.

## Display decisions

- NULL: dimmed italic badge; empty string: empty cell. Booleans: `true` / `false`. Numbers right-aligned. Newlines `⏎`, tabs spaces, 300-char cap.
- bytea: `\x` + 8 bytes + size (`[2.0 KB]`); JSON compacted by a token-preserving scanner (never re-serialised, so numbers are not altered).
- **Q2 decided: `IntervalStyle = 'postgres'`** (`1 day 02:03:04` instead of `P1DT2H3M4S`); design §6.5 updated. Golden files (`crates/saveslot-pg/tests/golden`) pin
  the text output of the types fixture on both servers.

## Not verified / known limits

- The UI has not been looked at (no screenshot facility here). Behaviour that depends on `DataTable` internals is untested: the row-number column (we rely on the
  row header `DataTable` shows in cell-selection mode), PgUp/PgDn/Home/End, and whether the `Enter` → inspect binding wins over `DataTable`'s own Enter handling
  (double-click and the context menu also open the inspector).
- Recent filters are an inline list under the bar (toggle button), not a dropdown menu; "Show hidden columns" is a status-bar button and a context-menu item.
- Frame-time numbers come from the synthetic bench, not from our delegate with real data.
