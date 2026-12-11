# Changelog

All notable changes to SaveSlot are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses [Semantic Versioning](https://semver.org/) (pre-releases while below 1.0).

## [Unreleased]

### Added
- **Many more export formats:** besides CSV and JSON, export to TSV, JSON lines, XML, an HTML table, Markdown, Excel (`.xlsx` with real numbers and dates), Parquet, and SQL: `INSERT`, `UPDATE` by primary key, or an upsert in PostgreSQL, CockroachDB or SQLite form. SQL can be written for a different database than the one you export from. See Exporting data (`docs/user/exporting.md`).
- **Export several tables at once:** right-click a schema and choose **Export tables…** to write one file per table into a folder.
- **Compressed exports and new destinations:** text exports can be gzip- or zstd-compressed, sent to the clipboard (up to 8 MB), and the folder can open by itself when the export is done.
- **Copy as** in the table grid now also offers JSON lines, XML, an HTML table and an SQL upsert.
- **Your own export formats (extractors):** write a small template to turn rows into any text format, such as a PHP array, a Python list or a wiki table, and use it from Export and from Copy as in the grid. A new Templates tab (**Edit templates…** in the grid's menu) shows a live preview on the rows you opened it from and points to the line of any error. Five examples are included. Templates run in a sandbox with no file or network access. See Extractors (`docs/user/extractors.md`).

- **Import data:** load CSV, TSV, JSON lines, JSON, Excel and Parquet files into a table. Right-click a table and choose **Import data…**, or a schema and choose **Import into new table…**. A wizard guesses the encoding, delimiter and header, matches file columns to table columns by name, suggests column types for a new table (with a `CREATE TABLE` you can edit), offers transforms (trim, empty → NULL, yes/no words, date patterns) and shows the first 100 rows as they will be loaded with problems in red. Choose to stop at the first bad row, skip bad rows, or write them to a file; load in one transaction or commit every N rows; optionally empty the table first. Imports run in the background, use each database's fastest load (`COPY` on PostgreSQL) and end with a summary of rows loaded and rejected. See Importing data (`docs/user/importing.md`).

- **Copy tables between connections:** copy a table, every table of a schema (**Copy tables to…**), or a query result (**Copy to a table…** in the results) into another schema, database or saved connection, including between PostgreSQL, CockroachDB and SQLite. You can also drag a table onto a schema in the tree. The dialog shows each column's type in the target (and lets you change it), and previews the `CREATE TABLE` with its key, indexes and foreign keys. Choose to create a new table, add to an existing one, or replace it, or copy only the structure. Copies run in the background in one transaction, with the same bad-row choices as imports. See Copying tables (`docs/user/copying.md`).
- **Dump and restore:** right-click a database and choose **Back up (dump)…** or **Restore…**. On PostgreSQL, SaveSlot runs `pg_dump`, `pg_restore` or `psql` with the connection's settings, offering every common option. It lists a dump's contents so you can restore only some items, and shows the tool's output live in Background tasks. It finds the installed tools by itself (or use the new **PostgreSQL client tools folder** setting) and warns before running a tool older than the server. Passwords never appear on the tool's command line. On SQLite, back up the database file and restore a backup's tables. See Dump and restore (`docs/user/dump-restore.md`).
- Background tasks can show a task's log (**Log**).
- **Run a SQL file:** right-click a database and choose **Run SQL script…** to run a `.sql` file of any size, read a piece at a time with little memory. Progress shows in Background tasks. When a statement fails, stop or log it and continue. Optionally run the whole file in one transaction, so a failure keeps nothing. psql commands are skipped and listed in the log. Read-only connections refuse scripts, and production connections ask first. See Run a SQL file (`docs/user/run-sql-file.md`).
- **Generate test data:** right-click a table and choose **Generate test data…** to fill it with realistic rows. Each column gets a suggested generator from its type and name, such as names, emails, addresses, numbers in a range, dates, values from a list, patterns like `???-####`, or sequences. You can change the generator, set a share of NULLs, and keep values unique. Primary and unique keys never repeat. Foreign keys use keys that exist in the referenced table, and you can fill the referenced tables first in the right order. A preview shows the first 20 rows. Rows load in the background through the import path, one transaction per table. See Generate test data (`docs/user/test-data.md`).
- **Search data:** right-click a database or schema and choose **Search data…** to find a value, such as an email address, in every table. Search for text that a value contains, equals or matches as a regular expression (PostgreSQL and CockroachDB), with or without matching case. Text columns are searched, and numbers, UUIDs and JSON when you ask. Results come in table by table with a preview of each matching row. Click a row to open its table filtered to it. Several tables are searched at once, and **Cancel search** stops right away. See Search data (`docs/user/data-search.md`).

### Changed
- **Redesigned table Structure view:** a summary at the top shows whether the table can be edited and how many columns, keys, foreign keys, references and indexes it has. Each part is a card you can fold away. Columns are sized to fit their content, so names and types no longer wrap, and long values show in full on hover. Primary key and foreign key columns get clear icons (they showed as empty boxes on some systems). Foreign key actions are coloured labels: **ON DELETE CASCADE** stands out in red. *Referenced by* reads *their column → ours*, and lists longer than 40 rows show 25 with a **Show all** button. See Table structure (`docs/user/table-structure.md`).
- **Clearer table status bar:** under a table, the bar now shows the **Total** rows (exact, or **≈** an estimate, with **Σ** beside it to count exactly), how many rows are **Loaded** out of the total with a small bar, how many are **Fetching** right now (with **Cancel**), the rows you are **Viewing**, and the time of the last fetch. Hover a part for what it means. See Viewing table data (`docs/user/data-viewer.md`).
- **Redesigned Settings:** a sidebar with icons for six pages (Appearance, Editor, Data, Connections, History, Advanced) and a search box, settings grouped in cards, and a plain-language description under every setting. Themes are picked from small colour previews, on/off settings are switches, and numbers have − and + buttons and show their unit. A dot marks each setting that differs from the default, with its own reset button and a **Reset page** button. The footer counts unsaved changes, and **Save** is available only when there is something to save. The PostgreSQL client tools folder has a **Browse…** button. See Settings and shortcuts (`docs/user/settings.md`).
- The **Disconnect** button in the title bar is red, and disconnecting (button, menu or Ctrl/Cmd+Shift+W) now always asks first, naming the connection. Query consoles are still saved and come back when you connect again.

### Fixed
- On CockroachDB 25.1 and later, a failed or cancelled import or copy no longer leaves behind the table it created. With **Replace**, it no longer leaves the old table dropped. CockroachDB commits a transaction before a schema change by default, so SaveSlot now turns that off for loads that create or drop tables.
- Copy as SQL and SQL exports from SQLite now write blob values as blob literals (`X'00ff'`), so running the SQL stores the same bytes instead of the text `\x00ff`. SQLite `BLOB` columns are also treated as binary in the grid (hex inspector, binary display formats).

### Internal
- Structure view rework (`structure.rs`): one card-style section renderer with fitted column widths, typed cells (code, type, badges, links, column markers) and the summary header. Unit tests cover the width fitting and short table names. Checked in a real window in light and dark themes on a SQLite table with 61 references.
- Table status bar: `StatusInfo` reports a typed `TotalRows` (exact, estimate, unknown) and the rows held and in flight instead of a preformatted label. The UI test for big tables also checks the loaded and fetching counts, and the layout was checked in a real window on a 250,000-row SQLite table.
- Settings dialog rework: every row is described once in `settings_view::SETTINGS` (page, group, label, description), which drives the sidebar counts, the search, the Modified filter and the "Search everywhere" settings results (replacing `SETTING_ENTRIES`). The locale key `settings-cat-general` became `settings-cat-appearance`. Tests: unit tests for the table and search, and a UI test for pages, search, the Modified filter, the unsaved count and Reset page. The layout was checked in a real window in dark and light mode.
- Phase 13j: test data (ADR-054). `saveslot-core::test_data` has built-in generators with a SplitMix64 seed, suggestions from column type and name, a row generator that keeps every key unique within a run and samples foreign keys, and `fk_order`. `saveslot-transfer::generate` prepares sequences and key pools, follows referenced tables, and loads through `copy_stream`. There is a new task kind Test data and a `GenerateTestData` action; the background runner's cancel flag is shared by scripts and test data. Tests: units and a proptest, integration on all three engines, UI tests, and an ignored 100k-row benchmark.
- Phase 13i: data search (ADR-053). `saveslot-core::data_search` builds one parameterised, bounded query per table and dialect (column choice by type, `LIKE` pattern escaping, scope and previews). `saveslot-pg::search` runs the tables over a pool of sessions with cancel through `cancel_until_idle`. The app has a search view kept by the workspace, and a `SearchData` action. Tests: query snapshots per dialect and mode, conformance tests on all three engines (including a cancel during a never-ending query), UI tests, and an ignored 500-table benchmark (`data_search_perf.rs`). `futures-util` gains the `alloc` feature in `saveslot-pg`.
- Phase 13h: run SQL file (ADR-052). `saveslot-core::script::ScriptSplitter` splits a file in chunks with the whole-text splitter. A property test checks it against whole-text splitting. `saveslot-transfer::script::run_script` runs the statements on their own session with the error policy, savepoints and cancel. There is a new task kind Script and a `RunSqlScript` action. Tests: integration on all three engines, UI tests, a conformance test for the CockroachDB load fix, and an ignored 2 GB benchmark (`script_perf.rs`: 27.2 s, RSS +28 MB).
- Phase 13g: dump and restore (ADR-051). `saveslot-core::pg_tools` holds the pure decisions: tool search order, version parsing, choosing the newest tool at least the server's major (with an older-tool warning), `pg_dump`/`pg_restore`/`psql` arguments, connection environment, pgpass line, `pg_restore --list` parsing, the `-L` file and archive detection. `saveslot-pg::tools` finds and runs the tools on the driver runtime (`tokio::process`) with streamed output, kill, a temporary `0600` `PGPASSFILE`, cleared inherited `PG*` variables, and a local forwarder for proxied connections. `saveslot-sqlite` gains backup (online backup API, cancellable) and restore (attach and copy in one transaction); `SessionHandle::sqlite_backup`/`sqlite_restore` expose them. Other changes: new capability `PG_CLIENT_TOOLS` (PostgreSQL); task kinds Dump and Restore; task logs capped at 5,000 lines; settings key `advanced.pg_tools_dir`. Tests: units, a conformance test that checks `/proc/<pid>/cmdline` and `environ` of a running `pg_dump` and restores selected items, and UI tests. The integration workflow installs the PGDG client 18 to run them. New dependency: `tempfile` (now a runtime dependency of `saveslot-pg` and `saveslot-app`); `tokio` gains the `process` and `io-util` features and `rusqlite` the `backup` feature.
- Phase 13f: cross-source copy (ADR-051). `saveslot-core::table_copy` maps columns and builds the target DDL (CREATE with key and NOT NULL, indexes after the load, foreign keys last; skipped indexes are listed). `saveslot-transfer::copy::copy_stream` streams a session's rows into a loader. `LoadSpec`'s `create_sql` becomes `setup_sql`/`finish_sql`, so DDL runs inside the load's transaction. The import task runner is generalised to run copies on two sessions. Tests: the type fixture across all nine engine pairs compared with `EXCEPT`, modes and error policies, and UI tests; an ignored 10M-row benchmark (`copy_perf.rs`: PG → SQLite 5.1 s, +13 MB; SQLite → CRDB 39.7 s, +10 MB; the PG read is within 2× of `psql \copy`).
- Phase 13e: import. Readers in `saveslot-transfer::read` (CSV/TSV with encoding detection through `chardetng`/`encoding_rs` and delimiter, quote and header sniffing; JSON lines and streamed JSON arrays keeping numbers exact through `serde_json`'s `raw_value`; Excel through `calamine` on a thread; Parquet) and `import_stream`, the reverse of the export pipeline. `SessionHandle::load` runs a whole load on the session (COPY on PostgreSQL, multi-row `INSERT` on CockroachDB, a cached prepared `INSERT` on SQLite) with savepoint-per-batch and row-by-row retry; `saveslot-core::load` holds the SQL, name matching, type inference, transforms and preview checks. New capabilities `COPY_FROM_STDIN` and `DISABLE_TRIGGERS`. ADR-049 gains the load details. Tests: reader units and proptests (no panic on any bytes), conformance tests for every load path and policy on all three engines, a round trip of the type fixture through every readable format on all three engines, and UI tests for the wizard. New dependencies: `chardetng`, `encoding_rs`; `calamine` moves from a test to a runtime dependency.
- The shipped extractor templates are checked out with LF line endings on every platform (`.gitattributes`), so the built-in examples write the same output on Windows and their snapshot test holds there.
- Phase 13d: template extractors in `saveslot-transfer::template` on MiniJinja (ADR-050, with an amendment for what the implementation settled: one environment per batch, `row_index` as an optional macro argument, lowercase booleans, the output counter and the `extension` setting). `saveslot-store` reads and writes `extractors/*.jinja`; the app has a template editor tab, template entries in the Export dialog and a `CopyAsTemplate` action that carries the template name (the first action with data). Tests: snapshots of the shipped examples, the sandbox (files, loops, floods, recursion), every example over the type fixture on all three engines, and a UI test for Copy as and the editor preview; an ignored benchmark streams 1M rows through the Python example (PostgreSQL: 116 MB in 4.5 s, memory +25 MB). New dependency: `minijinja`.
- Phase 13c: export writers for every format in `saveslot-transfer` (Markdown, XML, HTML and SQL share their row rendering with Copy as in `saveslot-core::extract`; Excel through `rust_xlsxwriter`, Parquet through `parquet`/`arrow` behind the default-on `parquet` feature). The export dialog takes several sources, a folder or the clipboard as destination, and compression; SQL exports of a table read its key on the export's session. ADR-049 gains the format details. New dependencies: `rust_xlsxwriter`, `parquet`, `arrow-array`, `arrow-schema` (and `calamine`, `bytes` for tests). The conformance crate has a type fixture table used by the new cross-engine export test (every format on SQLite, PostgreSQL and CockroachDB; SQL output is run back and compared with `EXCEPT`).
- Phase 13b: new crate `saveslot-transfer` (ADR-049) with the export pipeline: the format writer runs on its own thread behind a bounded queue of four batches, with cancel, abort and progress. The CSV, JSON and NDJSON writers moved there from `saveslot-core`, joined by a streaming CSV reader, gzip/zstd wrappers and the error policy for bad rows (stop, skip and log, write a rejects file). Exports run on the pipeline with no visible change. `saveslot-core::type_map` maps column types between engines; its table is `docs/type-mapping.md`, checked by a test. New dependencies: `zstd`, `flate2` and `futures-channel` (workspace). The 10M-row export benchmark moved to `saveslot-transfer`.
- Phase 13 (v0.6, data movement) is split into subphases 13a–13j, each with its own checklist and acceptance (`docs/phases/v0.6/`).
- Phase 13a: spikes S17 (COPY on CockroachDB: refused through the extended protocol, so CockroachDB will load with batched `INSERT`) and S18 (Excel and Parquet: constant-memory paths, Parquet +8.8 MB behind a feature); ADR-049 (`saveslot-transfer` crate and pipeline) and ADR-050 (MiniJinja extractor templates); `scripts/check-deps.sh` rules for the new crate. Spike harnesses in `spikes/copy`, `spikes/formats` and `spikes/template`.
- Contributor docs no longer describe a beta feature freeze: SaveSlot is in beta for the whole 0.x series (ADR-046), so features are accepted alongside fixes. The pull request and feature request templates, `CONTRIBUTING.md` and `.github/labels.yml` drop the `post-0.1` label.
- `cargo deny` accepts advisory RUSTSEC-2026-0543 (chrono is unmaintained, no fixed release) with a recorded reason: the pinned GPUI depends on chrono, so it cannot be removed yet. `serde` updated from the yanked 1.0.229 to 1.0.230.

## [0.5.0] - 2026-12-11

Phase 12 ("Grid Pro"): charts and maps of your results, new ways to view, filter and edit table data, and fast scrolling through very large tables.

### Added

**Look at your data in new ways**
- **Charts:** click **Chart** under any query result to see it as a line, area, bar, scatter or pie chart. Pick what goes on each axis, split the data into several series, and add up, average or count rows that share a value. Hover to read values, scroll to zoom, drag to move around, and save the chart as a PNG or SVG image. See Charts (`docs/user/charts.md`).
- **Maps:** results with locations (PostGIS or CockroachDB geometry, or latitude and longitude columns) can be shown on a map next to the grid. Click a point or shape to jump to its row, and the rows you select in the grid light up on the map. A background street map can be turned on in Settings. It's off by default, so nothing is sent over the network unless you choose to. See Maps (`docs/user/maps.md`).
- **Other views of the same rows:** besides the usual grid, you can flip a table on its side, look at one row at a time like a form, get a plain-text table you can paste anywhere, or open JSON and other nested values as a tree. Use the buttons at the bottom of the grid. See Viewing table data (`docs/user/data-viewer.md`).
- **Quick sums for a selection:** select some cells and a line under the grid shows their count, sum, average, median, smallest and largest value. The numbers match what the database itself would calculate, and a click copies one. See Viewing table data (`docs/user/data-viewer.md`).
- **Compare two results:** put two query results side by side to see which rows were added, removed or changed, with changed cells highlighted. F7 jumps to the next difference. See SQL editor (`docs/user/sql-editor.md`).
- **Arrange columns your way:** drag columns to reorder them, hide the ones you don't need, and pin the first few so they stay put when you scroll sideways. Hover a column name to see its type and description. SaveSlot remembers the layout for each table. See Viewing table data (`docs/user/data-viewer.md`).
- **Choose how values look:** show numbers with thousands separators or a fixed number of decimals, dates in your own format or time zone, and true/false as check boxes. This only changes what you see; the stored data is untouched. See Viewing table data (`docs/user/data-viewer.md`).

**Find what you're looking for**
- **Smarter filter and sort bars:** the filter bar suggests column names as you type and warns you about typos before you run anything. A new sort bar next to it shows how the table is sorted and lets you type a sort order directly. See Viewing table data (`docs/user/data-viewer.md`).
- **Filter with a right-click:** right-click a cell to show only rows with the same value (or a different, larger or smaller one), or use **Quick filter** to search a column. Filters appear as tags you can remove one by one. See Viewing table data (`docs/user/data-viewer.md`).
- **Find in the grid:** Ctrl/Cmd+F searches the rows on screen and steps through the matches. One click turns the search into a filter on the whole table. See Viewing table data (`docs/user/data-viewer.md`).
- **Follow links between tables:** when a cell points to a row in another table, Ctrl/Cmd+B takes you there, and **Back** returns you. You can also list every row that points at the current one, in a tab or in a panel under the grid. See Viewing table data (`docs/user/data-viewer.md`).

**Edit faster**
- **Editors for every kind of value:** Shift+Enter opens an editor that fits the cell: a formatter and checker for JSON and XML, a preview for images stored in the database, a calendar for dates, a list for arrays and fixed choices. See Editing data (`docs/user/editing-data.md`).
- **Change many cells at once:** select a block of cells to set them all to one value, clear them, fill a value down, or delete many rows in one go. Paste straight from a spreadsheet, either over existing cells or as new rows. If any cell can't be changed, nothing is. See Editing data (`docs/user/editing-data.md`).
- **Edit query results:** the rows of a simple query on one table (one that includes the table's key) can now be edited like the table itself, with the same review before saving. When a result can't be edited, SaveSlot tells you why. See Editing data (`docs/user/editing-data.md`).
- **Auto-submit:** an optional switch that saves each row as soon as you finish editing it, skipping the review step. It starts off, asks first on production connections, and isn't available on read-only ones. See Editing data (`docs/user/editing-data.md`).
- **More ways to copy:** copy selected rows as a Markdown table, as SQL `INSERT` or `UPDATE` statements, or as a `WHERE` condition, as well as CSV and JSON. See Viewing table data (`docs/user/data-viewer.md`).

### Changed
- **Scrolling far into big tables is fast:** jumping a million rows down now loads as quickly as the first page, in any sort order, and rows that change while you scroll are never skipped or shown twice. See Viewing table data (`docs/user/data-viewer.md`).
- **Query results sort properly:** numbers, dates and other values now sort in their natural order, the same way the database sorts them, instead of alphabetically. See SQL editor (`docs/user/sql-editor.md`).
- **Folders are easier to pick:** the *Folder* box in the connection form suggests your existing folders as you type. See Connections (`docs/user/connections.md`).
- **Longer filter history:** each table remembers your last 20 filters instead of 10. Filters from earlier versions are kept.
- **Copy as SQL `IN (…)`** writes true/false and special numbers correctly and lists each value only once.

### Fixed
- In a pinned query result, clicking a cell after running the query again could show or act on a different result's value.
- Showing or hiding CockroachDB's hidden columns briefly displayed rows under the wrong column names.
- Pasting a connection address with a mistake in it (for example a misspelt security setting) now explains the problem straight away, instead of silently leaving the form empty.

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

[0.5.0]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.5.0
[0.4.0]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.4.0
[0.3.0]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.3.0
[0.2.0]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.2.0
[0.1.0-beta.1]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.1.0-beta.1
