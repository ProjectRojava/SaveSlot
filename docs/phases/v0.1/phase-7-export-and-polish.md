# Phase 7: Export and Polish

| | |
|---|---|
| **Depends on** | Phase 3 (data viewer), Phase 4 (SQL editor). Ideally Phase 6 as well, for the end-to-end polish pass |
| **Unblocks** | Phase 8 |
| **Size** | M |
| **Design refs** | [§6.4 Export session](../../design.md#64-session-topology), [§11.2 Conventions](../../design.md#112-conventions), [§12.1 Files](../../design.md#121-files), [§13 Errors](../../design.md#13-error-handling-and-logging), [§14 Performance](../../design.md#14-performance-targets-beta) |

## Goal

The user can export tables and query results to CSV or JSON at any size without running out of memory. The app gets a settings screen, a consistent shortcut scheme, polished error and empty states, and a performance and accessibility pass so the beta feels finished instead of assembled.

## In scope

- Streaming export (CSV, JSON array, NDJSON) of a table (with current filter/sort), a query, or a loaded result set
- Export progress, cancel, and a background task list
- Settings screen + `settings.toml`
- Keyboard shortcut audit + shortcut help overlay
- Error, empty, and loading state polish
- Performance profiling pass against design §14
- Basic accessibility (focus order, contrast, font scaling)

## Out of scope

- Excel/Parquet export, import (post-0.1)
- Custom themes beyond light and dark
- Keybinding *editor* UI (overrides via `settings.toml` only)

## Work breakdown

### 7.1 Streaming export (driver)

- [ ] `Session::stream(sql, batch_size) -> RowStream` yields `RowBatch { columns (first batch), rows }` over an `mpsc` channel with backpressure (the writer controls the pace).
- [ ] Run on an **ephemeral export session** (design §6.4), so browsing stays responsive. Respect the session cap.
- [ ] For a table export: reuse the `PageRequest` query builder with no limit and the current filter/sort.
- [ ] For a query export: a single statement only. Reject scripts with more than one statement or non-row statements with a clear message.
- [ ] Implementation per ADR-003 (streaming simple query or `DECLARE` cursor + `FETCH 5000` loop inside a read-only transaction). Note the CRDB caveat: long-running transactions may hit retry errors on busy clusters. Use `AS OF SYSTEM TIME follower_read_timestamp()` as an **opt-in** "consistent snapshot, slightly stale" checkbox for CRDB.

### 7.2 Writers (`saveslot-core::export`)

- [ ] **CSV** via the `csv` crate. Options: delimiter (`,` `;` `\t` `|`), header row on/off, NULL representation (empty / `NULL` / custom), quote style (necessary / always), line ending (LF / CRLF), and UTF-8 BOM on/off (Excel compatibility).
- [ ] **JSON** array of objects and **NDJSON**. Values stay strings by default. An option types them: numbers and booleans become JSON numbers/bools by column type, and json/jsonb is embedded as raw JSON (validated, with a fallback to string).
- [ ] Writers are incremental (`fn write_batch(&mut self, batch)`) with buffered file I/O. Write to `<file>.partial`, then rename on success and delete on cancel/error.
- [ ] Unit tests: escaping edge cases (quotes, delimiters, newlines, unicode, NULL vs. empty) and JSON typing per type.

### 7.3 Export UI

- [ ] Entry points: the data tab toolbar "Export…", query result tab "Export…" (re-runs the statement unbounded), sidebar context menu on a table, and "Copy loaded rows as…" for loaded results only (no re-query).
- [ ] A dialog (`window.open_dialog`) with the format (`Select`), options (`Checkbox` / `Select` / `Input`), destination file (GPUI's save-path prompt, or `rfd` as a fallback), and a scope summary ("Table public.orders, filter: status='open', ≈ 2.3M rows").
- [ ] An `ExportTasks` global entity tracks running exports. A status bar indicator opens a popover listing rows written, bytes, rate, elapsed time, Cancel, and "Show in folder" when done. Progress updates are throttled (≤ 10 `cx.notify()` per second).
- [ ] Notify on completion or error with a notification (`window.push_notification`).
- [ ] Quitting during an export → a confirmation dialog.

### 7.4 Settings

- [ ] `settings.toml` (versioned, atomic writes) + a Settings view (its own workspace tab or window) built with GPUI Kit form components, with these sections:
  - **General:** theme (light/dark, plus "system" if GPUI exposes the OS appearance; see Phase 0; optionally any built-in GPUI Kit theme via `ThemeRegistry`), UI font size, editor font + size
  - **Data:** page size, max rows for query results, NULL display text, timezone for sessions (UTC/local), show hidden columns default, show system schemas
  - **Connections:** max sessions per profile, connect timeout, default statement timeout (off)
  - **History:** max entries, clear history (with confirmation)
  - **Advanced:** log level, open log folder, open config folder
- [ ] Changing session-level settings (timezone, statement timeout) applies to new sessions and shows "applies to new connections".
- [ ] Keybinding overrides: a `[keybindings]` table in `settings.toml` mapping chords to action names, applied with `cx.bind_keys` after the defaults (documented, no UI).

### 7.5 Shortcuts and command help

- [ ] Audit `keymap.rs`: every action has a default `KeyBinding` per platform (Cmd on macOS, Ctrl elsewhere) and an explicit key context (`Workspace`, `Sidebar`, `DataGrid`, `SqlEditor`, `Dialog`, `ConnectionManager`).
- [ ] Audit for conflicts with GPUI Kit's built-in `Editor` / `Input` / `DataTable` bindings. Resolve them by context precedence or by choosing different chords.
- [ ] A `ShowShortcuts` action (`F1` / `Ctrl+/`) opens a dialog listing actions and chords by context, generated from the keymap so it can't drift.
- [ ] Optional, if cheap: a command palette (`Ctrl+Shift+P`) listing all actions, built from the same registry.

### 7.6 UX polish pass

- [ ] Empty states: no profiles ("Add your first connection" + docs link), empty table, empty query results, no history.
- [ ] Loading states: consistent `Spinner` + elapsed time + Cancel everywhere (connect, tree node, page, count, query, describe, export).
- [ ] Errors: every `DbError` and `ConnectErrorKind` path shows title + human message + expandable details + "Copy details". Audit for any `unwrap()`/`expect()` on user-reachable paths (clippy `unwrap_used` in app crate).
- [ ] Notifications: dedupe repeated identical errors (by notification id), and cap the visible count.
- [ ] Window title reflects the profile, DB, and tab. Remember window size/position.
- [ ] Application menu (macOS menu bar; GPUI-drawn fallback on Linux/Windows) with the main actions, so they're discoverable.
- [ ] Final pass on icons, spacing, and alignment against the light and dark themes. Check environment-tag tint contrast.
- [ ] About dialog: version, git hash, license (AGPL-3.0), and links (repo, issues).

### 7.7 Performance pass (against design §14)

- [ ] Add `tracing` timing spans to connect, the tree load, page fetch, describe, and grid frame. Use a `--perf` flag to log a summary.
- [ ] Profile with `cargo flamegraph` / `samply` on: cold start, 500-table tree, 100k-row scroll, 10M-row export.
- [ ] Fix the top offenders. Likely candidates: expensive work inside `render_td` (precompute display strings per page), `cx.notify()` storms from progress or timer updates (throttle them), whole-workspace re-renders where only one entity changed (split state into smaller entities), and copying cell text instead of sharing `Arc<str>` / `SharedString`.
- [ ] Memory check: 100k × 30 loaded cells < 300 MB, and export memory stays flat.

### 7.8 Accessibility basics

- [ ] All interactive elements are reachable by keyboard (focus handles with `tab_stop`), with a visible focus ring.
- [ ] Contrast ≥ WCAG AA for text in both themes (including NULL badges and dimmed type names).
- [ ] The UI scales with the font size setting (100–200%) without clipped layouts.
- [ ] Accessibility tree: GPUI exposes UI to assistive tech through AccessKit. Give custom elements roles and labels, and implement `cell_label` / `row_label` in both table delegates.
- [ ] Manual screen reader check per platform: VoiceOver (macOS), Narrator/NVDA (Windows), and Orca (Linux, depends on the AT-SPI adapter). Headless tests don't prove screen reader behavior. Document the real status per platform in the README.

## Acceptance criteria

1. Exporting a 10M-row table to CSV completes with flat memory (< 150 MB over baseline). The UI stays usable during the export, and Cancel stops it and removes the partial file.
2. The CSV opens correctly in LibreOffice and Excel (with BOM), including values with commas, quotes, newlines, and unicode. NULL vs. empty follows the chosen option.
3. JSON typed export produces valid JSON (validated by `jq` in a test) with numbers/bools/json typed and everything else as strings.
4. A query result export re-runs the statement unbounded. A truncated result in the grid can be exported in full.
5. Settings persist and take effect (page size, max rows, theme, font size immediately; timezone on new sessions).
6. The shortcut overlay lists every shortcut, and there are no conflicts in any focus context.
7. All design §14 targets are met or have a documented exception with an issue filed.
8. No reachable panics in a 30-minute exploratory session on each OS (crash log empty).

## Testing

- Unit: CSV/JSON writers, options matrix, keymap conflict detection (a test asserting unique chords per context).
- Integration: stream export from both DBs for the type fixture → compare to golden CSV/JSON. Cancel mid-stream → no partial file, session returned.
- Manual: perf measurements recorded in `docs/perf/beta-baseline.md` with hardware details.

## Risks

- **CRDB long-running export transactions** hit retry errors under write load. The opt-in follower read mitigates this. Otherwise, show the error and suggest the follower read option.
- **GPUI Kit upgrade temptation:** a newer release may fix a polish issue. Upgrade only through the ADR-002 policy (one deliberate upgrade PR, full test pass), not mid-polish.
- **Scope creep in polish.** Time-box it. Anything not blocking the acceptance criteria goes to a `post-0.1` issue label.

## Definition of done

The acceptance criteria pass, the perf baseline document is committed, and every open "polish" item is either fixed or labeled `post-0.1`.
