# Changelog

All notable changes to SaveSlot are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses [Semantic Versioning](https://semver.org/) (pre-releases while below 1.0).

## [Unreleased]

### Added
- **Filter and sort bars that know your table:** the filter bar completes the table's columns, functions and keywords as you type and points out unknown columns or syntax errors before you apply. A new **ORDER BY** bar beside it shows the current sort (header clicks included) and takes a list like `created_at DESC, id`; anything other than plain columns with ASC/DESC is refused with a message. See `docs/user/data-viewer.md`.
- **Follow foreign keys:** Ctrl/Cmd+B on a foreign-key cell opens the referenced row; **Show referencing rows…** lists the tables that point at a row and opens their rows in a tab or in a **detail split** below the grid that follows your selection. A **Back** button returns to where you came from. Setting: **Foreign-key navigation opens a new tab** (off: the table's open tab is reused). See `docs/user/data-viewer.md`.
- **Aggregates for the selection:** select a range of cells (click, Shift+click, drag or Shift+arrows) in a table or a query result and a line under the grid shows count, non-null, distinct, sum, average, median, min and max. Sums and averages of numbers are exact and match the server's own `sum()`/`avg()` text; click a figure to copy it. Query results now support range selection and copy a selected block as tab-separated text. See `docs/user/data-viewer.md`.
- **Transposed, record, text and tree views:** tables and query results can be shown with columns as rows, one row at a time as a form (with column types and comments, stepping through rows), as a `psql`-style aligned text table you can copy, or as a tree in which JSON values, arrays and composite values open into their parts. Switch with the buttons in the footer. See `docs/user/data-viewer.md`.
- **Quick filters:** right-click a cell and choose **Quick filter on this column…** to filter that column by *contains* (ignoring case), *equals*, a *from … to* range, or *is (not) NULL*. On tables the filter runs on the server; on query results it filters the fetched rows. See `docs/user/data-viewer.md`.
- **Filter by value:** right-click a cell in a table to filter by it: equal, not equal, less or greater than, starts with, is (not) NULL, or any of the selected values. Conditions show as removable chips, combine with the typed filter, and also apply to row counts and exports. Values are always sent as parameters. Query results offer the same filters on the rows already fetched. See `docs/user/data-viewer.md`.

- **Value editors:** Shift+Enter on a cell opens an editor suited to its type: JSON with format, validate and the path at the cursor; XML with format and a well-formedness check; binary values as a hex dump with an image preview (PNG, JPEG, GIF, WebP) and load from / save to file; arrays as a list of elements to add, remove and reorder; dates with a calendar; enums as a list of their values; booleans as true / false / NULL. Enter opens it straight away for JSON, XML, binary and enum columns. See `docs/user/editing-data.md`.

- **Edit many cells at once:** with a range selected, **Set value…**, **Set NULL** and **Set DEFAULT** apply to every selected cell, **Fill down** (Ctrl+D) copies the top row into the rows below, and Delete marks all selected rows. **Clone row** adds a copy of a row without its key. **Paste** (Ctrl+V) pastes tab-separated or CSV cells at the selection, and **Paste as new rows** (Ctrl+Shift+V) adds a row per pasted line, with a dialog to match pasted columns to the table's when they don't line up. If any cell is refused, nothing changes. See `docs/user/editing-data.md`.
- **Arrange columns:** drag a column header to move it; hide columns, freeze the first columns so they stay in view when scrolling sideways, or pick columns in the new **Columns** dialog. Hovering a header shows the column's type, key, NOT NULL and comment. The layout is remembered per table and connection. See `docs/user/data-viewer.md`.
- **Display formats per column:** thousands separators and decimals for numbers, `strftime` patterns for dates and times, timestamps shown in the session's time zone, this computer's or UTC, binary as hex, base64 or text, booleans as true/false or a check box. Formats change only the display; copies and edits use the stored values. See `docs/user/data-viewer.md`.
- **More "Copy as" formats:** Markdown table, SQL `INSERT`, SQL `UPDATE` (by primary key), and a `WHERE` clause matching the selected rows, next to CSV, JSON and `IN (…)`. See `docs/user/data-viewer.md`.
- **Find in the grid:** Ctrl/Cmd+F searches the loaded rows, outlines matches and steps through them with Enter/F3 and Shift+Enter/Shift+F3; **Search server-side** turns the search into a filter on the whole table. See `docs/user/data-viewer.md`.
- **Compare query results:** compare two results of a console side by side, matching rows by key columns or by position. Changed, added and removed rows are coloured, changed cells highlighted, a summary counts them, and F7 / Shift+F7 jump between differences. See `docs/user/sql-editor.md`.
- **Edit query results:** when a console query reads from one table and includes its key (for example `SELECT id, email FROM users WHERE …`), its rows can be edited, deleted and applied like a table's, with the same review and checks; the query runs again afterwards. Other results say why they can't be edited (a join, grouping, a missing key column…). See `docs/user/editing-data.md`.
- **Charts of query results:** **Chart** in a result's footer draws it as a line, area, bar, scatter or pie chart. Pick the x column (dates and times give a time axis), one or more value columns, a column to split into series, how rows with the same x combine (sum, average, count, min, max) and the order of categories. Hover for values, scroll to zoom, drag to pan, and export as PNG or SVG. Large results stay fast. A pinned result keeps its chart settings. See `docs/user/charts.md`.
- **Maps of query results:** **Map** in a result's footer draws a geometry or geography column (PostGIS and CockroachDB), or latitude and longitude columns, as points, lines and polygons beside the grid. Click a feature to select its row in the grid; rows selected in the grid are highlighted on the map. Scroll to zoom, drag to pan. A background map from a tile server you choose can be turned on in Settings; it is off by default, so maps make no network requests unless you ask. See `docs/user/maps.md`.
- **Auto-submit:** an editing-toolbar toggle that applies each row change as soon as you finish it, one transaction per row, without the review step. Off when a table opens; asks first on production connections; not available on read-only ones. See `docs/user/editing-data.md`.

### Changed
- **Copy as SQL `IN (…)`** now writes booleans as `TRUE`/`FALSE`, quotes `NaN` and `Infinity` (which are not valid unquoted), and lists each value once.
- **Choose an existing folder for a connection:** the connection form's *Folder* field now lists your folders as you type (Down shows them all), and an arrow button at its end opens the full list. Typing a new path still creates a folder. See `docs/user/connections.md`.
- **Longer filter history:** each table now remembers its last 20 filters (was 10), stored with your query history in SaveSlot's local database. Filters remembered by earlier versions are brought over on first start.
- **Query results sort by value:** numbers exactly (including very large numerics), dates and times chronologically, arrays, ranges and network addresses as the server orders them, following CockroachDB where it differs. See `docs/user/sql-editor.md`.
- **Fast deep scrolling:** tables with a key are now paged by key instead of by position, so a page a million rows down loads as fast as the first, in both directions and with any sort, and rows changed while you scroll are never skipped or shown twice. A far scrollbar jump reads one page by position and continues by key; the status bar then says "showing about …", since row numbers there can shift as rows change above. See `docs/user/data-viewer.md`.

### Fixed
- **Pinned query results:** selecting a cell in a pinned result after running again could act on another result (for example Inspect showed another result's value).
- **Showing or hiding CockroachDB's hidden columns** no longer shows the rows already loaded under the wrong columns for a moment while the table reloads.
- **Pasting a connection URL that can't be used now says why:** before, a `postgresql://` URL with a problem (for example a mistyped `sslmode`) left the form unfilled with no message unless you pressed Enter. The reason now shows under the box as soon as you paste, and the `sslmode` message lists the accepted values.

### Internal
- SaveSlot stays at 0.x (ADR-046): no 1.x version is planned. The release-hardening milestone is v0.10 and ships 0.10.0; "post-1.0" and "1.1" plans now say "after v0.10" or "a later milestone". The roadmap is now `docs/roadmap.md` and the Phase 18 plan `docs/phases/v0.10/phase-18-release.md`.
- Dev builds compile dependencies (GPUI and its layout and text engines) optimised (`[profile.dev.package."*"] opt-level = 2`); SaveSlot's own crates stay unoptimised for fast incremental builds. Unoptimised, one grid redraw took about 38 ms, so the row hover highlight lagged the pointer; a release build takes about 5 ms. The first dev build after this change rebuilds every dependency.
- Maps (Phase 12m, ADR-048): `saveslot-core::geo` (EWKB reading, 4326 → 3857 projection, view fitting, pan/zoom, culled and binned layout with hit testing, XYZ tile grid) with unit and property tests; `saveslot-app::geo` (`GeoView`, canvas painter, grid selection sync, tile fetcher); `[map]` settings; new dependencies `wkb` 0.9, `geo-types` 0.7 and `geo-traits` 0.3 (`saveslot-core`), `ureq` 3 (rustls) and `futures-channel` 0.3 (`saveslot-app`); a `postgis` service in `dev/docker-compose.yml` and the `SAVESLOT_TEST_POSTGIS_URL` test variable; UI tests on SQLite and PostGIS, driver tests on PostGIS and CockroachDB; user page `docs/user/maps.md`.
- Charts (Phase 12l, ADR-047, amending ADR-036): `saveslot-core::chart` (series building and aggregation from typed values, downsampling, pan/zoom, axis ticks, pixel layout, SVG writer) with unit, snapshot and property tests; `saveslot-app::chart` (`ChartView`, canvas painter, PNG export); `resvg` 0.49 added as a direct dependency of `saveslot-app` (already built by GPUI); UI test on SQLite; user page `docs/user/charts.md`.
- Result compare (Phase 12k, ADR-045): `saveslot-core::row_diff` (match by key or position, aligned rows, cell-level changes, navigation) with unit and property tests; `Cell` now implements `Hash`; the reusable `DiffView` component (`diff_view.rs`) that Phase 14's text diff builds on; `query_tab/compare.rs` with the compare dialog; key context `DiffView` with F7 / Shift+F7; UI test on SQLite.
- Editable query results (Phase 12j, ADR-044): `ColumnMeta::origin` is now a `ColumnOrigin` filled by the drivers (prepared row descriptions on PostgreSQL/CockroachDB, rusqlite's `column_metadata` feature on SQLite); catalog query `OriginTable` and `SessionHandle::origin_table`; `saveslot-core::result_edit` and `saveslot_lang::query_shape` with table tests; conformance test `column_origins.rs` on all three engines; result-grid editing in `grid/result/editing.rs` and `query_tab/result_edit.rs`; UI tests on PostgreSQL, CockroachDB and SQLite.
- Column layouts, display formats, Copy as and find (Phase 12i, ADR-043): `saveslot-core` modules `column_format`, `layout`, `extract` (the `Extractor` trait Phase 13 extends) and `find`, plus `filter::search_filter`, with unit, snapshot and property tests; `copy::format_sql_in_list` replaced by the `IN` extractor; `saveslot.db` migration 5 (`column_layouts`) and `ColumnLayouts` in `saveslot-store`; loaded pages re-arranged in place when columns move; `data_tab/columns.rs`; `saveslot-app` now enables chrono's `clock` feature for the local time zone; UI tests on SQLite.
- Bulk editing and auto-submit (Phase 12h, ADR-042): `saveslot-core::bulk` (paste parsing, placement, column mapping, clone values, one-change sets) with unit and property tests; all-or-nothing range operations in the grid; `data_tab/bulk.rs` with the Set value and paste mapping dialogs; apply errors reported in one place. UI tests including the 1,000-row paste applied in one transaction on PostgreSQL and CockroachDB.
- Value editors (Phase 12g, ADR-041): `saveslot-core::value_edit` with unit and property tests; catalog query `EnumLabels` and `SessionHandle::enum_labels` with conformance test `enum_labels.rs` on all three engines; `value_editor.rs` replaces the inspector's edit mode (the inspector is read-only again); UI tests for each editor, including a 5 MB jsonb round trip and a PNG in bytea.
- `saveslot-core::folders::matching` (folder suggestions, unit-tested) and a UI test for the form's folder list.
- Aggregates (Phase 12f, ADR-034 §4): `saveslot-core::aggregate` copies PostgreSQL's `numeric` division scale and CockroachDB's 20-digit rounding and number spelling, with unit and property tests; conformance test `aggregates.rs` compares the figures over 100,000 `numeric` cells with the server's on PostgreSQL, CockroachDB and SQLite. `value::canonical_text` is now part of `saveslot-core` (the `testing` feature that exposed it to tests is gone). Shared `grid::selection::Selection` for result grids; UI tests for both panels.
- Grid views (Phase 12f): `saveslot-core::views` (transpose, aligned text table, value trees with a JSON reader that keeps number text and key order, PostgreSQL record literals), with unit and property tests (every document `serde_json` writes parses; arbitrary text never panics); `grid::views::AltView` with UI tests on results and tables.
- Foreign-key navigation (Phase 12e, ADR-040): `saveslot-core::fk_nav` (`fk_links`, the single lookup for Phase 14's virtual keys; `row_filters`), navigation as value filters, detail views on their own data session. Conformance test `fk_navigation.rs` on PostgreSQL, CockroachDB and SQLite; UI tests for go-to, back, referencing rows and the detail split. Test helper `run_sql` takes any string.
- Phase 12 ("Grid Pro") is split into subphases 12a–12m (`docs/phases/v0.5/`).
- Spikes S15 (charts) and S16 (maps and geometry parsing) are recorded in `docs/decisions/spikes.md`, with their harnesses in `spikes/chart` and `spikes/geo`. New decisions: ADR-034 (exact decimal values), ADR-035 (keyset paging) and ADR-036 (charts and maps).
- Typed values behind the grid's text cells (`saveslot-core::value`): parsers for every PostgreSQL, CockroachDB and SQLite type the grid shows. Not used by the interface yet. A conformance test round-trips 10,000 random server values per type, and a measurement test checks parse speed. New dependencies: `chrono` and `rust_decimal` in `saveslot-core`.
- `CLAUDE.md`: every change now adds a changelog line.
- Keyset paging (Phase 12c, ADR-035): `saveslot-core::keyset` query builder, `Dialect::nulls_first_when_ascending`, `SessionHandle::fetch_keyset_page`, page boundaries in the paged grid. Conformance tests walk tables by key on all three engines (including under concurrent inserts) and check the plans use an index; an ignored benchmark measures deep pages.
- Filter history moves to `saveslot.db` (migration 4, `saveslot-store::FilterHistory`); the UI state file's `recent_filters` is read once to import and no longer written. Filter and `ORDER BY` bars: `saveslot-lang::FilterContext` analyses the bar's text as a `WHERE` or `ORDER BY` clause of the table; ADR-039: no local/server toggle; tables sort and filter on the server, query results on the fetched rows. Quick filters: `ValueOp::{AtLeast, AtMost, Contains}` and the shared bar `grid/quick_filter.rs`; conformance `value_filter.rs` covers the new operators on all three engines. A visible-window typed-value cache was measured and not built: parsing is about 20% of a 100k-row numeric sort (0.47 s → 0.37 s release), the rest is the comparison itself. `saveslot-core::order_text` parses and formats the sort (ADR-038: the bar takes columns only, since keyset paging seeks on them). Unit tests in all three crates; UI tests type into the real field.
- Typed comparison for local sort and filter (Phase 12d, `saveslot-core::value::compare`): exact numeric order, dates and timestamps with infinities, arrays, ranges, `inet`, and CockroachDB's own order for float `NaN` and `inet`. A conformance test checks the local order against each server's `ORDER BY`. Query results now sort with it; the old number-or-text comparison (`compare_values`) is removed.
- Filter by value (ADR-037): `saveslot-core::filter` (`ValueFilter`, `ValueOp`), rendered with bound parameters in the page, keyset, count and export statements; `SessionHandle::stream` and export jobs now carry parameters on both engines. Conformance test `value_filter.rs` runs every operator through all four paths on PostgreSQL, CockroachDB and SQLite; UI tests cover tables and query results.

## [0.4.0] - 2026-12-10

Phase 11 ("SQL language engine I"): a SQL editor that understands your queries, safety checks before risky statements, and a refreshed look.

### Added
- **Smarter SQL editor:** completion for keywords, tables, columns, functions and whole joins (Ctrl/Cmd+Space or as you type); underlines for syntax errors and unknown or ambiguous names; colours by meaning; hover info; parameter hints; Go to declaration (Ctrl/Cmd+B); **Problems** and **Structure** tabs; folding; and new editing commands such as extend selection, duplicate line and **Run inner query**. Works with PostgreSQL, CockroachDB and SQLite syntax, even in half-typed statements. See `docs/user/sql-editor.md`.
- **Formatter:** Alt+L tidies the selection or the whole script, keeping every comment in place. The style is configurable in `code-style.toml`. See `docs/user/formatting.md`.
- **Guard rails:** on production connections SaveSlot asks before risky statements such as `UPDATE`/`DELETE` without a `WHERE`, `TRUNCATE` or `DROP`. Rules per environment are set in `settings.toml`. **Run in transaction and roll back** (Ctrl+Alt+Shift+Enter) previews what a script would do without changing any data. See `docs/user/guard-rails.md`.
- **Query parameters:** `:name`, `?`, `$1` and `${name}` in a script ask for values when you run it. Values are sent safely as parameters, never pasted into the SQL, and recent values are remembered (except for names like `password`). See `docs/user/query-parameters.md`.
- **Better results:** result tabs can be pinned, renamed and closed in bulk. The new **Output** tab (formerly Messages) lists every statement you ran with its timing and outcome; click one to jump to it. PostgreSQL and CockroachDB consoles have a schema selector.
- **Copy connection string:** copies a `postgresql://` URL with the password left out, safe to share.

### Changed
- **Refreshed interface:** a single compact title bar, icon toolbars with shortcut tooltips, tidier query options, tabs with counts, helpful empty screens, and a new pixel-art app icon and logo. See `docs/user/interface.md`.
- **New connection dialog:** adding or editing a connection opens a tabbed dialog. Paste a `postgresql://` URL to fill in every field at once, and you'll be asked before unsaved changes are discarded. See `docs/user/connections.md`.
- **Connection details at a glance:** selecting a connection shows its address, sign-in, security, the server it reached last time and when, with Connect, Edit, Duplicate and Delete buttons.
- **No duplicate connections:** SaveSlot won't save two connections to the same place, and **Duplicate** now opens a prefilled form for you to adjust. Existing connections are untouched.
- Deleting a connection now says exactly what is removed, and that the database itself is not touched.
- The cell editor stays in place inside the cell; Shift+Enter opens the full editor.
- Empty tables and filters with no matches now explain why and offer **Add a row** or **Clear filter**.
- Read-only connections block writes before they reach the server, with a clear message.
- Ctrl/Cmd+Enter on a blank line between two statements now runs the one above.
- New consoles are named `console 1`, `console 2`, …, and closing one that still holds a script asks first.
- After a schema change, only the affected schemas are refreshed in the explorer.

### Removed
- The leftover *Async demo* button on the connection screen.

### Fixed
- Tables on some CockroachDB clusters (such as CockroachDB Cloud) were wrongly shown as read-only.
- CockroachDB's `:::` type annotations (e.g. `1:::INT`) are no longer reported as syntax errors.
- Confirming a NULL cell without typing no longer turns it into an empty string.
- Clicking away from an open cell editor no longer loses what you typed.
- A table that couldn't be described no longer says "still loading" forever; it shows the error and a **Retry** button.
- Pressing Enter after pasting a connection URL no longer also connects the selected profile.
- The empty-table icon no longer overlaps the column headers.
- Running the statement at the cursor no longer crashes when the cursor sits next to an emoji or other multi-byte character.

## [0.3.0] - 2026-12-07

Phase 10 ("Model"): an object model, a new explorer, SQLite and search.

### Added
- **Object model:** every database is read into a typed model (tables, views, routines, triggers, types, sequences, dependencies) and cached in `saveslot.db`. The explorer opens from the cache, then reads only the schemas that changed.
- **Explorer:** objects grouped by kind with columns, indexes, keys, triggers and partitions, badges (PK, FK, unique, partitioned, RLS, unlogged, virtual), favorites, a `kind:` filter, system objects on request, and all databases of a server on request.
- **Object tools:** view source and Copy DDL, quick documentation (Ctrl+Q), an Info tab with sizes, a Dependencies tab, editing comments of objects and columns with a preview, and a read level per schema (names, structure, sources).
- **Schema checks:** an optional interval (Settings → Connections) re-checks open databases for changes made by other clients; off by default.
- **CockroachDB:** a Jobs tab with pause, resume and cancel, and ranges per table.
- **SQLite:** open, create and browse SQLite files, with the same editing and export as the other engines (see `docs/user/sqlite.md`).
- **Search and navigation:** Go to Object (Ctrl+N), Find Action (Ctrl+Shift+A), Search Everywhere (Ctrl+K or Shift twice), search in sources (Ctrl+Shift+F) and Back/Forward between tabs (see `docs/user/search-and-navigation.md`).

## [0.2.0] - Unreleased

Phase 9 ("Connected"): connection options, transactions, the local database and the shell.

### Added
- **Password sources:** ask every time, `~/.pgpass`, an environment variable, or a command (no shell, 10 s limit, output never saved or logged) instead of the keychain.
- **Proxies:** connect through SOCKS5 or HTTP CONNECT proxies, with TLS inside the tunnel and working cancel.
- **Session options:** timeouts, application-name suffix, extra settings, a startup script and keep-alive per connection.
- **Transaction modes** (Auto-commit, Manual, Smart; Smart by default for PROD connections), isolation levels, savepoints, a "Tx open 12s · 3 statements" badge and an idle-transaction warning. Ctrl+Alt+Enter commits.
- **Local database** (`saveslot.db`, SQLite): query history now uses full-text search, with result filters and age-based retention; `history.jsonl` is imported automatically.
- **Console restore:** consoles and their text come back after a crash or restart.
- **Connection folders:** group profiles in nested folders, with a colour tag that children inherit.
- **Background tasks:** exports queue as tasks with progress in the status bar; quitting lists running tasks.
- **Services window:** every session with its state, Cancel and Reconnect; consoles can share a session (and its transaction).
- **Settings window:** categories, search, a "Modified" filter and per-setting reset; saving keeps the comments in `settings.toml`. Editor font, size, line height and ligatures.
- **Localization groundwork:** user-visible text is moving into a Fluent bundle (`en-US`).

## [0.1.0-beta.1] - Unreleased

First public beta. SaveSlot is a native desktop client for PostgreSQL and CockroachDB.

### Added
- **Connections:** saved profiles, connect from a URL or a form, TLS (`disable` … `verify-full`, CA and client certificates), CockroachDB Cloud options, passwords in the OS keychain (or for the session only), read-only profiles and a PROD colour tag.
- **Schema browser:** databases, schemas, tables, views, materialized views and foreign tables with lazy loading and a filter.
- **Table viewer:** paged grid for large tables (server-side sort and filter), cell inspector (text, JSON, hex), copy as TSV/CSV/JSON/SQL `IN`.
- **SQL editor:** syntax highlighting, run statement / run all, cancel, per-statement results with error positions, transactions, query history.
- **Table structure:** columns, keys, indexes, constraints, partitions and generated DDL.
- **Safe editing:** buffered edits, review dialog with the exact SQL, one transaction per apply, optimistic conflict checks, automatic retry of serialization failures (never of an ambiguous commit), guard rails when closing, sorting, refreshing or quitting with pending changes.
- **Export:** streaming CSV, JSON and NDJSON of a table (with the current filter and sort), a query or the loaded rows; progress, cancel and partial-file cleanup.
- **Settings, shortcuts, help:** `settings.toml` and a settings dialog, a shortcut overlay (F1) with `[keybindings]` overrides, About and "Report a bug".
- Packaging for Linux (`.tar.gz`, `.deb`; x86_64 and aarch64), macOS (`.app` in a `.tar.gz`; Apple Silicon and Intel) and Windows (`.zip`), with SHA-256 checksums.

### Security
- A `password=` (or `sslpassword=`, `passfile=`, token…) query parameter in a connection URL is no longer stored in `connections.toml`.

- Updated `tokio-postgres`, `postgres-protocol`, `bytes`, `url` and `crossbeam-epoch` to versions without published advisories (a malicious server could previously crash the client with a malformed row or exhaust CPU through a huge SCRAM iteration count). SaveSlot's own PEM loading no longer uses the unmaintained `rustls-pemfile`.
- `cargo deny` (licenses, advisories, sources) now runs in CI.

### Known limitations
- Builds are unsigned: macOS Gatekeeper and Windows SmartScreen warn on first start (see `docs/user/install.md`).
- Paging uses `OFFSET`: deep pages of very large tables are slow.
- No editing of query results, no import, no schema editing, no SSH tunnels.
- No built-in cloud IAM authentication (AWS RDS/Aurora, Google Cloud SQL, Azure). Use the **Command** password source with the provider's CLI instead (see `docs/user/connections.md`).
- Connection poolers in transaction mode (PgBouncer) are not supported.
- Tables without a primary key or a NOT NULL unique key are read-only (on PostgreSQL).
- PostgreSQL DDL reconstruction omits triggers, policies, grants and storage parameters.
- Platform floor: macOS 15+, Windows 10+, Linux with a working Vulkan driver (some VMs and remote desktops will not work).
- Screen reader support has **not** been verified on any platform.
- Several design §14 performance targets have not been measured yet (see `docs/perf/beta-baseline.md`).

[0.4.0]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.4.0
[0.3.0]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.3.0
[0.2.0]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.2.0
[0.1.0-beta.1]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.1.0-beta.1
