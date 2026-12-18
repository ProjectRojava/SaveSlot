# Changelog

All notable changes to SaveSlot are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses [Semantic Versioning](https://semver.org/) (pre-releases while below 1.0).

## [Unreleased]

### Added

- **SaveSlot Pixel themes** (Dark and Light): a retro look in the SaveSlot logo's colours. Controls are square; tabs, the status bar, toolbars, the connection list and the selected cell get 2 px borders and stepped corners; icons are pixel art; SaveSlot's own short labels (buttons, tab names, section headers) use a pixel font, while names and values from your database, SQL and messages keep the normal fonts. If the pixel font is hard to read, turn on **Regular font for labels** (Settings → Appearance). To go back, pick SaveSlot Pastel or any other theme in Settings → Appearance; every other theme looks as it did before. See `docs/user/settings.md`.
- The status bar shows how long the last database operation took. Click it to see the last 200 (statements, page loads, applying changes, schema loads, exports, imports, connecting), with slow ones in amber and failed ones in red. Nothing is saved to disk.
- The **Recent actions** panel is easier to read. Each action shows its total like a run timer, and each step has a plain name (*Read columns*, *Estimate rows*, *Rows 1–500*, *Statement 2 of 3*) with a bar showing its share of the time. The slowest step is marked in gold. The panel narrows to fit the window, so times are no longer cut off.
- The status bar's time now covers your whole last action: opening a table shows the sum of its connect, column read, describe, row estimate and page loads (*Open public.orders · 412 ms*), and clicking it splits the total into those steps. Scrolling, sorting, filtering, applying changes, running a script, Explain, connecting, the object dialogs, exports, imports and dumps each count as one action. Steps are timed from when the database starts on them, so work queued behind other work is not counted twice.
- The filter and ORDER BY bars are now small SQL editors: names, keywords, strings and numbers are coloured by what they are (columns, functions, keywords), unknown columns and syntax errors are underlined, hovering a name says what it is, and the completion menu opens as you type (columns, functions, keywords, and a column's allowed values after `=`).
- The filter bar lists the values a column is limited to after `=`, `<>`, `!=`, `<`, `>` and inside `IN (…)`, and narrows them as you type: enum types, inline `ENUM(…)`/`SET(…)` types and plain `CHECK (col IN (…))` lists, so it works the same on every engine whose model carries them.
- **Find usages / rename…** on tables, views, sequences and columns (Alt+F7 in the explorer): lists usages in open consoles and a folder of scripts, previews the rename with a checkbox per occurrence, rewrites scripts all-or-none, and runs the database rename through the guarded runner.
- **Tab** expands a live template (`sel`, `selw`, …) and walks its placeholders; where no template is spelled it still indents.
- **Maintenance…** is also offered on schemas, indexes and the database. CockroachDB restore can list the backups at a destination, and backup and restore accept a KMS key. Administration tabs get user and database filters, and **Explain** on a top statement opens the plan. Plans can be saved to a file, CockroachDB can copy the DistSQL link, and an Explain is recorded in the history.
- Administration tabs have a filter box (Activity queries and users, setting names, statement text, role names), and the Roles view shows a membership tree (who belongs to whom, with admin option and cycles marked).
- **Grants…** on tables, views and schemas: a roles × privileges matrix (click a cell: granted, with grant option, none), column privileges on PostgreSQL, and the default privileges of a schema, with the exact `GRANT`/`REVOKE`/`ALTER DEFAULT PRIVILEGES` shown before **Execute**, **Copy SQL** or **Open in console**.
- **Role form** now covers replication, bypass row security, connection limit, valid until, memberships and a password. The password is hashed (SCRAM-SHA-256) on your machine; the preview, history and errors show `PASSWORD '***'`, never the password or hash.

- **Maintenance…** on tables and materialized views: `VACUUM`, `ANALYZE`, `REINDEX`, `REFRESH MATERIALIZED VIEW` (PostgreSQL), `VACUUM`/`ANALYZE`/`REINDEX` (SQLite) and `ANALYZE`/`SPLIT AT`/`SCATTER` (CockroachDB), with the options in a form, the exact statement shown, lock warnings, and a background task you can cancel. Read-only connections refuse and production ones ask first.
- **Backup, restore, export, import…** for CockroachDB: starts the server's own jobs from a dialog and opens the jobs tab on them. Credentials in destinations and the encryption passphrase are masked in the preview, history and messages. See `docs/user/administration.md`.

- Administration views for PostgreSQL and CockroachDB, under **Database objects**: **Activity** (sessions with filters, auto-refresh, open the query in a console, cancel a query or end a session after a confirmation that names the session and says so on production connections; refused on read-only connections), **Locks** (the blocking chain as a tree, deadlocks shown once), **Server settings** (changed from default, copy a `SET` statement into a console), **Top statements** (`pg_stat_statements` or CockroachDB statistics, sort by time, calls or rows, open or explain in a console, a how-to-enable note when the extension is missing) and **Roles** (attributes and memberships). A missing privilege is explained instead of failing. See `docs/user/administration.md`.

- **Inspections:** the SQL editor now warns about code the server accepts but that is probably a mistake: `UPDATE`/`DELETE` without `WHERE` (an error on production profiles), `= NULL`, comparisons of mismatched types, `NOT IN` over a column that can be empty, unused CTEs and aliases, `ORDER BY` in a subquery, accidental cross joins, columns missing from `GROUP BY`, conditions that cannot use an index, `SELECT *` in views, and syntax your server version does not have. Findings are listed by id in **Problems**. Each can be turned up, down or off in `inspections.toml` in the config folder, or hidden with `-- saveslot:ignore <id>` (next statement) or `-- saveslot:ignore-file <id>`. See `docs/user/inspections.md`.
- **Quick fixes (Alt+Enter):** fix a finding in one step, qualify an ambiguous column, add an alias, create a missing table or column (opens the table form), try a write inside `BEGIN … ROLLBACK`, or suppress an inspection.

- **JSON and JSONPath in strings:** a string the editor can tell is JSON (cast to `json`/`jsonb`, an argument of `jsonb_*` functions, a value for a JSON column, the right side of `@>`) is checked, with the error underlined at its place inside the string, and coloured. `jsonb_path_*` and `@?`/`@@` strings are checked as JSONPath (PostgreSQL).
- **Refactorings (Alt+Enter):** rename an alias, a `WITH` query or one of its columns (a small dialog asks for the name; a rename that would change what the query means is refused with the reason), introduce an alias, expand `*` to columns and collapse them back, extract a subquery into a `WITH` query, and inline a `WITH` query.
- **PL/pgSQL:** function, procedure and `DO` bodies are read as code. Missing `END`/`THEN`/`LOOP`/`;`, names that are neither variables nor columns, variables that are also columns (the server's "ambiguous" error) and unused variables or parameters are reported, in the editor and in the routine editor; keywords and variables are coloured, blocks fold, and variables are completed. On CockroachDB, `PERFORM`, `EXECUTE`, `FOREACH`, `GET DIAGNOSTICS`, `CASE` statements and loops over a query are flagged as not supported.
- **Find usages (Alt+Enter on a table or column):** lists every place in the current script that uses the object, split into reads and writes.
- **Explain and Explain Analyze (Ctrl+Alt+E, Ctrl+Alt+Shift+E):** show the plan of the statement at the caret in a new **Plan** panel: a tree with estimated and actual rows, how far off the estimate was, loops, self and total time, buffers and the node's details, plus advice (large sequential scans under a selective filter, estimates more than 10x off, sorts and hashes that spill to disk, nested loops over a large outer input, filters that throw most rows away). Explain Analyze of an `INSERT`, `UPDATE` or `DELETE` runs it and rolls it back, also inside your open transaction (the plan says "Executed and rolled back"); read-only profiles refuse it and production profiles ask first. Diagram, flame graph and *Compare with previous run* views are in the panel. SQLite shows its query plan.
- **Live templates and postfix completion:** type `sel`, `selw`, `ins`, `upd`, `del`, `cte`, `exists`, `case` or `tx` and accept the completion to insert a statement with a selected placeholder; add your own in `templates/*.toml` in the config folder. After a table name, `.sel` and `.count` write a query on it; after a column, `.isnull` and `.cast`; after a parenthesised query, `.exists`.

### Changed

- SaveSlot Pixel is the new default look. If you used the default SaveSlot Pastel theme, you are moved to SaveSlot Pixel once and told how to switch back; other themes are kept.

### Fixed

- Number columns no longer show long values in exponent form (`4.455e+08`): the grid writes them out in full (`445500000`) by moving the decimal point in the text, so nothing is rounded. Copy, edit and export still use the server's own text, and extreme values (beyond about 1e+20 or 1e-10) stay in exponent form. Column formats (grouping, decimals) now also apply to such values.
- You can type a space in the filter and ORDER BY bars again: the grid's space shortcut (cycle a boolean) was taking the key, so `and`, `or` and other words ran together.
- The filter and ORDER BY bars no longer keep suggesting the word you just finished (`and`) after you type a space, and accepting a keyword such as `and` or `or` adds a space so the next column completes straight away.
- Cancelling a maintenance task while it was still connecting did not stop it; it now stops before the first statement. A maintenance task's history line now ends as `ok` or `error` instead of staying `unknown`.
- Administration tabs stop auto-refreshing while another tab is in front.

### Internal

- `docs/user/inspections.md` is checked out with LF line endings everywhere (`.gitattributes`), so its "page matches the generated one" test passes on Windows CI.
- The CockroachDB "terminating the blocker unblocks the waiter" test finds its own blocker anywhere in the blocking tree; other tests running at the same time can add roots that sort first, which made it fail now and then in CI.
- Settings format version 2. A missing `settings.toml` is told apart from an upgrade by earlier state (`connections.toml`, `saveslot.db`), so it is read before `saveslot.db` is opened, and a `version = 2` file is written on first start.
- Pixel theme review fixes: stepped corners on bordered boxes are painted after the box (GPUI paints a border over its children), the strip-tab underline is 2 px again in every theme, data in the status bar and the Recent actions popover keeps the UI font, and the Pixel Light SQL keyword colour passes 4.5:1. Tests read the painted quads for the corner order and the underline, and the contrast test covers the syntax and keyword colours.
- Shared builders draw 2 px borders, stepped corners and pixel labels in the pixel themes.
- Departure Mono (OFL 1.1) bundled.
- Icons switch through GPUI Kit's icon resolver; Pixelarticons (MIT) bundled. The app's asset source (`assets::Assets`) serves the pixel set over GPUI Kit's, and tests check that every icon the app and the library draw has a pixel drawing.
- ADR-081 (pixel themes); phase 15s.
- Pixel icon contact sheet (`docs/superpowers/plans/pixel-icons-contact-sheet.html`): every pixel icon at 16, 24 and 32 px on both pixel backgrounds, reviewed and approved by the owner.
- Design for pixel themes (a retro look as the new default, with the current themes one choice away): `docs/superpowers/specs/2026-12-17-pixel-theme-design.md`. A throwaway font spike picked Departure Mono for labels. The implementation plan is `docs/superpowers/plans/2026-12-17-pixel-themes.md`.
- Timings are engine-neutral. A session's command envelope can only be opened through `Envelope::open`, which starts the step's clock, so a future engine's actor cannot skip it. `OpKind::SqliteJob` is now `OpKind::EngineCall`. New conformance tests (`saveslot-conformance/tests/timing.rs`) make every engine report an action's named steps and time a queued command from its start.
- Recent actions redesign: `SessionHandle::step` and `OpRecord.step` name steps, and `saveslot_core::timing::splits` computes each step's bar share and the slowest step. The design and plan are in `docs/superpowers/`.
- ADR-080: operation timings are grouped by user action. `ActionTag` and the grouped `OpLog` in `saveslot-core::timing`, `SessionHandle::in_action` and `connect_in`, and a start mark on every session command, which each actor sets when it takes the command off its queue. Tests cover the grouping, the start-of-work timing and the open, scroll, sort, apply and run-script actions.
- `saveslot-core::timing` (`OpRecord`, `OpLog`), a timing sink on `DriverRuntime` that times every session command from queueing to answer, `SessionHandle::labelled`/`background`, and ADR-079. The status bar's latency label now uses the shared `duration_label`.
- The filter bars moved from the plain input to the code-editor engine with a `BarProvider` (completion, hover, semantic colours) over `FilterContext`, which gained `semantic_tokens` and `hover`; the console's token encoding is shared. The engine is multi-line, so a line break typed by Enter or pasted is taken out, and auto-closing of quotes and brackets is off in the bars.
- ADR-078 (dependency updates): a `cargo update` at the start of each phase, breaking-version bumps once per release, exact pins moved only when needed, and a weekly `Advisories` workflow that runs `cargo deny check advisories` so new advisories surface without a PR.
- `apply_edits` and `locate` in `saveslot-lang`, `distsql_request`/`distsql_url` and the `DISTSQL_PLAN` capability, `show_backups` and KMS options in the job builders, per-view administration sessions, a delimited-import conformance test, and an unprivileged-role test on both servers.
- `membership_tree`, `filter_statements`, `HistoryStore::finish`, per-dialect role DDL snapshot test, and a cancel test on both servers.

- Grants model (`GrantsEditor`, default-privilege text parser) in `saveslot-schema`, `SessionHandle::object_grants`, `SchemaError::scrubbed`, `COLUMN_PRIVILEGES` capability, and tests on PostgreSQL and CockroachDB.
- ADR-077; `saveslot_core::maintenance`, `saveslot_schema::cockroach_jobs` (statement builders, `mask_uri`, `scrub`), `TaskKind::Maintenance`, `RunJob::Statements`, `Capabilities::{MAINTENANCE, BACKUP_RESTORE, GENERIC_PLAN, CLUSTER_SETTINGS}`; tests: maintenance statements per engine and version, every offered action on SQLite, PostgreSQL and CockroachDB, a CockroachDB backup/restore and export/import round trip on `nodelocal`, credential masking in every URI form, UI tests for the task, read-only and production guards, and that no credential reaches the preview, a message or the history.
- Not done in 15q–15r: a cancel test on a long `VACUUM FULL`; the history entry of maintenance and job starts stays `unknown` (not updated when the task ends); no `SHOW BACKUPS IN` picker (the backup is typed); no KMS/encryption-key options besides the passphrase; `EXPORT` is not a job, so it has no jobs-tab progress; the dialogs open from a table's menu only (not from schema, database or index nodes); no UI shown in a real window; no Avro/delimited import round trip test; no property test for `scrub` beyond a non-ASCII case.

- ADR-076 (administration views and role passwords); `Capabilities::{ACTIVITY, CANCEL_SESSIONS, LOCKS, SERVER_SETTINGS, STATEMENT_STATS}`; `saveslot-model::admin` (blocking tree, filters, privilege messages), `saveslot-pg::admin` (live reads, signal, SCRAM verifier, default privileges, effective table privileges), `saveslot_schema::default_privilege_statements`; integration tests on PostgreSQL and CockroachDB (a blocker is terminated and the waiter proceeds; a role with a password logs in; a default privilege applies to a later table), UI tests for every view, the read-only refusal and the production confirmation.
- Not done in 15m–15p: 15m inline results is dropped from v0.8 (spike S30 found no block decoration API); a text filter box and by-user/database filters in the views (the filters exist and are tested, only buttons are wired); reads still use the database's own session instead of a dedicated one, and auto-refresh does not stop when the tab is hidden; the unprivileged-role integration test; Cockroach lock details beyond waiter/holder; **the grants editor, the effective-privileges picker, the default-privileges tab and the finished role dialog (password entry in the UI)** of 15p; Roles has no membership graph.

- 15i–15l: `saveslot-core::plan` (plan model, PostgreSQL JSON, CockroachDB text and SQLite parsers, advice, node matching, tree layout, flame geometry, and the wrap/refuse decision for safe `EXPLAIN ANALYZE`; ADR-075 implemented, except the new `Capabilities` flags and `Dialect::explain_sql` forms, which the decision code replaces); `saveslot-lang::templates` and the scope loader for code style (`StyleLayer`), templates and extractors (`merge_named`), with two-scope tests. Not done from 15i–15l: the template editor in settings, Tab expansion and tab-stop chains (the kit has none, so templates insert with the first placeholder selected only through completion), prompting for parameters before Explain, plan export to a file, expand/collapse in the tree, pan and zoom and click-to-zoom in the views, the DistSQL diagram, the side-by-side compare layout and raw-text diff, and the 500-node render measurement in a real window (only parse and layout time is measured).
- 15e–15h: `saveslot-lang` gained `literal` (unescaping with offset maps), `json`, `jsonpath`, `plpgsql` (the PL/pgSQL reader lives here, not in `saveslot-sql`, because it needs the analysis to resolve names), `refactor` and `usages` (find usages, rename edits and `ALTER … RENAME` statements, search and rename plans over many sources). `saveslot-store` gained `script_files` (read a folder of `.sql` files; rewrite many files all or none, refusing files that changed since the search). Not done yet from 15h: searching other consoles, drafts, view and routine sources and folders from the UI, the database object rename dialog with its preview, renaming inside PL/pgSQL bodies, and the integration tests against PostgreSQL, CockroachDB and SQLite.

- Inspection framework (`saveslot-lang::inspect`: registry, profile layers, suppression, generated docs page, fixtures and a 500-statement generated gate set) and quick fixes; ADR-073 (inspections), ADR-074 (edits and refactorings) and ADR-075 (query plans); spikes S21, S22, S30 and S31 (`docs/decisions/spikes.md`, `spikes/plans/`). S30 was API reading only, not run in a window. The inspection settings page and the perf gate of 15b are not done yet.

- Agent-skills configuration added under `docs/agents/` (issue tracker, triage labels, domain docs) and referenced from `CLAUDE.md`.
- Phase 15 (v0.8, "Insight") is rewritten against what v0.7 left and split into subphases 15a–15r: language (inspections, quick fixes, PL/pgSQL, JSON, refactorings, find usages and rename, templates), performance (plan model, safe `EXPLAIN ANALYZE`, plan views and compare, inline results) and administration (activity and locks, settings and top statements, roles and grants, maintenance, CockroachDB jobs). It reserves ADR-073 to ADR-075 and spikes S30 and S31, corrects the PostgreSQL versions and how renames behave on each engine, keeps project-wide features for Phase 17, and is now sized XL.

## [0.7.0] - 2026-12-13

Phase 14 ("Schema tools"): create, change, compare and draw your database's structure, always seeing the exact SQL before anything runs. Also easier-to-read data grids, a clearer table form and connections screen, and a black SaveSlot Pastel Dark theme.

### Added

**Change your tables and other objects**
- **New table… and Modify table…:** create or change a table in a form: its name, columns, keys, foreign keys, checks, indexes and comment. On PostgreSQL you can also partition a new table and set storage options, and row-level security on PostgreSQL and CockroachDB.
  - The SQL that will run is shown as you type, and anything that would delete data is marked **Careful**.
  - **Modify table…** opens in the table's own tab, in place of its Structure view, so you have room to work. It asks before you close the tab with changes you haven't run.
  - If someone changes the table while you are editing, nothing runs: your edits are moved onto the new version for you to check.

  See Schema tools (`docs/user/schema-tools.md`).
- **Create and change other objects:** dialogs for views, materialized views, indexes (on PostgreSQL, built without locking the table if you like), sequences, schemas, extensions, enum, composite and domain types, and roles. Each shows the SQL it will run.
- **Edit functions, procedures, triggers and rules:** open them with **Edit…** or create them with **New function…**, **New procedure…**, **New trigger…** and **New rule…**. When the server rejects your code, the mistake is underlined where it happened. **Run** asks for the arguments, and you can go back to any of the last 30 versions you compiled. See Functions and triggers (`docs/user/routines.md`).
- **Drop safely:** **Drop…** in the sidebar lists everything that depends on the object and shows the exact SQL before anything is removed. Tabs showing what was dropped close by themselves.

**Compare and copy structure**
- **Compare schemas:** compare a schema with another one, with a saved snapshot, or with a folder of `.sql` files. See each difference side by side, tick the ones you want, and get a migration script. The script is never run for you.
- **Save model snapshot** keeps a schema's structure so you can compare against it later, or with another connection.
- **Generate SQL:** write the SQL that recreates a schema or some of its objects, in an order that runs. Options include dropping first, `IF NOT EXISTS`, owners, grants and comments, and the tables' rows as `INSERT` or `COPY`.

**See how your tables connect**
- **ER diagrams:** **Show diagram** on a schema or a table draws its tables and the links between them. Pan, zoom, drag tables around, choose how much detail to show and how far to follow links, and export as SVG, PNG, Mermaid, PlantUML or DBML. SaveSlot remembers your arrangement.
- **Virtual foreign keys and columns:** tell SaveSlot about links and calculated columns your database doesn't declare. Virtual links work for jumping between related rows and for join suggestions in the editor, and appear dashed in diagrams. Virtual columns show, read-only, in the table's data. Nothing is changed in the database.

### Changed

**Easier to read**
- **Numbered, striped grids:** the data grid and query results number their rows and shade every other one, so long rows are easier to follow. Click a row number to select the row, or Shift+click to select several. Rows you've added but not saved show **new**.
- **A clearer table form:** each column is one row with its name, type, Not null, key and default, and its rarer settings open from a button on the row. Keys, foreign keys, checks and indexes are tidy tables too. A heading says how many statements will run, and a proper loading screen shows while the table is read.
- **Keyboard shortcuts:** the shortcuts window groups them into cards in two columns and draws each key as a key cap.
- **SaveSlot Pastel Dark** has a black background with grey panels. Your chosen colour still shows on buttons, selection and SQL keywords.
- **Connections screen:** folders each have their own colour, with a header, a count and lines showing what is inside. Add connections or sub-folders from the folder's header, and drag connections and folders in or out. The details panel is wider on big screens, groups details under Server, Access and Activity, and says what production and read-only mean before you connect.
- The splash screen stays a little longer (about 5 seconds) and shows who made SaveSlot.

**More complete**
- The DDL view on PostgreSQL now includes storage settings, the tablespace, and a partition's own indexes and constraints. Its first line says which server it came from and what it leaves out.
- Hover help for a type shows its values or fields, and for a domain its base type, default and checks. (The first time you connect after updating, SaveSlot reads your schemas again to pick this up.)
- Changing a table no longer loses the owner, permissions or triggers of a view that has to be recreated.

**Tidier**
- The **+** at the end of the tab strip is gone: it did the same as **New query console** in the title bar (or Ctrl/Cmd+T).

### Fixed
- **Modify table…** and **New table…** could stay on "Reading the schema…" for minutes, above all on CockroachDB over a remote connection. They now read only the table and what depends on it, and a new table opens at once.
- CockroachDB: a view could show the definition of a view with the same name in another schema, in the DDL view, comparisons and generated scripts.
- CockroachDB: reading a schema no longer fails with "materialized view … is being added" while a materialized view is being built.
- The sidebar no longer fails to load a database when a schema is dropped while it is being read.
- Windows: SaveSlot no longer opens a console window beside it that would close the app when closed. The tools it runs (`pg_dump`, `pg_restore`, `psql`, password commands) don't open one either.
- Restoring a backup into PostgreSQL 15 or 16 with client tools version 17 or newer works now. It used to stop at once with "unrecognized configuration parameter transaction_timeout". Parallel jobs aren't available for these restores.

### Internal
- ADR-072: the table form's narrowed read (`ModelScope`, schema filters narrowed to oids), with a conformance test that it writes the same statements as a whole-schema read on every engine.
- The table form reports when it is finished instead of closing its dialog, so the Structure tab can host it; ADR-071, and UI tests of editing in the tab on PostgreSQL, CockroachDB and SQLite.
- Phase 14r: the diagram tab, `diagrams.toml` (sharing its reading and writing with `virtual.toml`) and UI tests on all three engines.
- Phase 14q: the new `saveslot-diagram` crate (scene, its own layered layout, routing and exports; `rust-sugiyama` was tried and dropped because it can loop forever) and ADR-070.
- Phase 14p: `saveslot-core::virtual_schema`, `virtual.toml` storage and ADR-069.
- Phase 14o: the compare tab, `saveslot-schema::Migration`, snapshot storage (local database migration 7) and ADR-068.
- Phase 14n: `saveslot-schema::read_ddl` builds a model from `.sql` files and reports what it cannot read; property tests round-trip the generator's own scripts (ADR-067).
- Phase 14m: `saveslot-core::text_diff` and a text mode for `DiffView`, side by side or unified (ADR-066; `similar` pinned as a direct dependency).
- Phase 14l: `saveslot-schema::generate_script`, a `saveslot-transfer::sql_script` writer for statements with streamed rows, and `SqlOptions::overriding` for `GENERATED ALWAYS` identity columns (ADR-065).
- Phase 14k: `saveslot-schema::ObjectDraft` and `RoleDraft`, `SessionHandle::roles` and `available_extensions`, and new capability flags; `Capabilities` is now 64 bits (ADR-064).
- Phase 14j: `saveslot-core::routine` (error positions), `saveslot-schema::routine` (compile and call statements), a `routine_versions` table in `saveslot.db`, the `ROUTINES`, `TRIGGERS` and `RULES` capabilities and ADR-063.
- Phase 14i: the object model (version 4, so cached models are read again) holds routine, trigger and policy definitions and every object's privileges; the diff engine and DDL generators cover functions, procedures, triggers, rules, row-level security policies, owners and grants (ADR-062), and the random-schema test generates them.
- Phase 14e: `saveslot-schema` writes DDL for PostgreSQL and CockroachDB (`script`), and a live property test applies the difference of random schema pairs (8 per engine per run, 1,000 nightly). The diff now ignores CockroachDB's hidden primary key and compares its unique constraints as unique indexes. The PostgreSQL DDL tab is written by the generator; `saveslot-core::format_pg_ddl` is removed. `table_copy::copy_ddl` stays (ADR-059 amendment).
- Phase 14f: DDL for SQLite, with the table rebuild where `ALTER TABLE` cannot make a change. A statement can require that it returns no rows, so a rebuild that would break a foreign key rolls back (ADR-060).
- Phase 14g: `saveslot-schema::TableDraft` holds the table dialog's edits, renames and stale-table rebase; `Capabilities::TABLE_REBUILD` and `IDENTITY_COLUMNS`. UI tests run on SQLite.
- Phase 14h: the object model holds enum, composite and range types, domains, storage parameters, tablespaces and what a partition has from its parent (model version 3). The diff and the DDL generator cover types, domains, extensions, partition attach and detach, and materialized views (also `WITH NO DATA`); the random schema generator and the live property test include them, and new tests change them with rows in place (ADR-061).
- Testing: a PostgreSQL image with realistic, repeatable data baked in (`dev/seed`, Compose profile `seeded`, port 54323) for manual testing, and tests against it (`SAVESLOT_TEST_SEED_URL`).
- Phase 14a: ADR-058 (schema diff semantics), ADR-059 (schema code and runner), spikes S19, S20 and S26.
- Phase 14b: one schema change runner (`SessionHandle::run_schema`), capabilities for transactional DDL and `DROP … CASCADE`.
- Phase 14c: the object model now holds sequences, identity and generated columns, index keys, constraint details and engine-specific table options; cached models are read again once (model version 2).
- Phase 14d: new `saveslot-schema` crate with the schema diff engine for schemas, tables, sequences and views, and a random schema generator for tests. Not used by the app yet.
- `saveslot-pg::tools::restore_command` and `plain_restore_command` choose how a restore runs: `pg_restore` itself, or, for servers older than 17, SQL from `pg_restore -f -` (or a plain file) streamed into `psql` without `SET transaction_timeout` (`saveslot-core::pg_tools::ScriptFilter`, preamble only). With a single transaction SaveSlot sends `BEGIN`, and `COMMIT` only after the whole script arrived (ADR-051 amendment). Unit tests cover the filter and the cut-off script; the conformance test restores an archive and a plain dump through the shared commands.
- CI: a Windows clippy error (a Unix-only test helper) is fixed, and the dump test now waits for `/proc/<pid>/cmdline` to be filled in instead of failing now and then.
- Docs: Phase 14 (schema tooling) is split into subphases 14a to 14r (`docs/phases/v0.7/`). Tables go end to end on all three engines first, then the other object kinds. The plan now covers an object model complete enough to diff, a shared runner for schema changes (drop preview ships first), reading DDL files into a model, ADR-059 on where the schema code lives, and spike S26 on CockroachDB DDL.
- Docs: the AI assistant (AI-1 to AI-6) is taken out of v0.9 and parked, not scheduled for any release. Phase 17 is now "Workspace" (`docs/phases/v0.9/phase-17-workspace.md`), the roadmap marks AI as not scheduled, and the plan is kept in `docs/phases/later/ai-assistant.md`.
- Docs: a sketch of v0.11 "Reach" in the roadmap (§14.1): what slips out of v0.10, DuckDB as a Tier 2 engine, `saveslot-lsp` working from the cached object model, and capacity held back for fixes users report. The WASM plugin API is left out on purpose. Draft phase files for it in `docs/phases/v0.11/`: Phase 19 (DuckDB), Phase 20 (language server) and Phase 21 (carry-over, field fixes and release).
- Tree lines are computed in `saveslot-core::folders::tree_guides`; moving a folder now also checks that its sub-folders stay within the nesting limit. Tests cover both and moving in and out of folders.
- Unit tests for the connection details panel's width and its grouping of facts.

## [0.6.0] - 2026-12-12

Phase 13 ("Data movement"): get data into and out of your databases, copy it between them, back it up and search it. Also a fresh look for the sidebar, the status bar, table structure and Settings, and a splash screen and animations that show what SaveSlot is doing.

### Added

**Get data out**
- **Export to many more formats:** besides CSV and JSON, save rows as TSV, JSON lines, XML, an HTML table, Markdown, an Excel spreadsheet (with real numbers and dates), Parquet, or SQL statements that recreate them. The SQL can be written for a different kind of database than the one you export from. See Exporting data (`docs/user/exporting.md`).
- **Export several tables at once:** right-click a schema and choose **Export tables…** to save each table as its own file in a folder.
- **Smaller files, more places to send them:** exports can be compressed (gzip or zstd) or copied straight to the clipboard (up to 8 MB). The folder can also open by itself when the export is done.
- **More Copy as choices:** copy selected rows as JSON lines, XML, an HTML table or an SQL upsert.
- **Make your own export formats:** write a small template that turns rows into any text you need, such as a PHP array, a Python list or a wiki table, and use it from Export and Copy as. A live preview shows the result on your own rows and points to the line of any mistake. Five examples are included, and templates can't touch your files or the network. See Extractors (`docs/user/extractors.md`).

**Get data in**
- **Import files:** load CSV, TSV, JSON, JSON lines, Excel and Parquet files into a table (right-click it and choose **Import data…**) or into a new one (right-click a schema and choose **Import into new table…**). SaveSlot does most of the setup for you:
  - it works out how the file is laid out and matches its columns to the table's;
  - it suggests column types for a new table;
  - it shows the first 100 rows as they will be loaded, with problems in red.

  You choose what happens to rows that don't fit: stop, skip them, or save them to a separate file. Imports run in the background and end with a summary. See Importing data (`docs/user/importing.md`).
- **Fill a table with test data:** right-click a table and choose **Generate test data…** to add realistic rows. Each column gets suitable values from its name and type: names, emails, addresses, dates, numbers in a range and more. Keys never repeat, and links to other tables point at rows that exist. A preview shows the first 20 rows. See Generate test data (`docs/user/test-data.md`).
- **Run a SQL file:** right-click a database and choose **Run SQL script…** to run a `.sql` file of any size without loading it all into memory. Choose whether to stop or carry on when a statement fails, or run the whole file as one transaction so that a failure changes nothing. Read-only connections refuse scripts, and production connections ask first. See Run a SQL file (`docs/user/run-sql-file.md`).

**Move and protect data**
- **Copy tables between connections:** copy a table, every table of a schema, or a query result into another schema, database or connection, even between PostgreSQL, CockroachDB and SQLite. You can also drag a table onto a schema in the sidebar. Before anything is copied, you see each column's type in the destination and can change it. A copy either finishes completely or changes nothing. See Copying tables (`docs/user/copying.md`).
- **Back up and restore:** right-click a database and choose **Back up (dump)…** or **Restore…**.
  - On PostgreSQL, SaveSlot runs the standard `pg_dump`, `pg_restore` and `psql` tools for you with your connection's settings. It finds the installed tools by itself, lets you restore only part of a backup, and shows the tools' output live. Your password never appears on their command line.
  - On SQLite, it backs up the database file and restores tables from a backup.

  See Dump and restore (`docs/user/dump-restore.md`).
- **Follow background work:** Background tasks can show a task's log (**Log**).

**Find data**
- **Search every table:** right-click a database or schema and choose **Search data…** to find a value, such as an email address, wherever it is stored. Results arrive table by table, with a preview of each matching row. Clicking one opens its table filtered to that row, and **Cancel search** stops at once. See Search data (`docs/user/data-search.md`).

**A livelier SaveSlot**
- **Splash screen:** SaveSlot starts with a short animated splash: the slots light up, the name spells out and *PRESS START* blinks. The connections appear by themselves after about 2.5 seconds, or at once when you press a key or click. You can turn it off in Settings → Appearance → **Splash screen**. See The SaveSlot window (`docs/user/interface.md`).
- **Animations that show what SaveSlot is doing:** small pixel-art animations appear wherever something is happening:
  - while a view loads or a query runs;
  - while connecting or reconnecting;
  - while your changes are saved, followed by a check and *Changes applied*;
  - while background tasks move data;
  - where there is nothing to show;
  - when something fails.

  If you prefer things still, the new **Reduce motion** setting (Settings → Appearance) shows them as still pictures and skips the splash.

### Changed
- **A clearer sidebar:**
  - Every kind of object has its own icon and colour, and key columns show a key or a link.
  - Faint guide lines show where each row belongs, and long names end with "…".
  - The selected row is clearly marked.
  - The view buttons are now one **View options** menu, next to a new **Collapse all** button.
  - When your filter matches nothing, the sidebar says so and offers to clear it.

  See Schema browser (`docs/user/schema-browser.md`).
- **A more useful status bar:** the bottom bar has new and clearer items.
  - The environment is a coloured block, so *PRODUCTION* stands out.
  - A coloured dot and the time a round trip to the server takes show the connection's health. It is measured only when you connect or click it, so an idle connection stays idle. A lost connection shows **Disconnected**; click it to reconnect.
  - A shield shows whether the connection is encrypted.
  - Warnings show when a console has a transaction open or there are changes you haven't applied.
  - SaveSlot's own CPU and memory use is shown.

  Hover any part for what it means. See The SaveSlot window (`docs/user/interface.md`).
- **Clearer table structure:** a summary at the top says whether the table can be edited and what it contains. Each part is a card you can fold away, columns are sized to fit, and risky foreign key actions such as **ON DELETE CASCADE** stand out in red. See Table structure (`docs/user/table-structure.md`).
- **Clearer row counts under a table:** the bar shows the total rows (exact, or **≈** an estimate you can count exactly with **Σ**), how many are loaded, how many are being fetched (with **Cancel**), and which ones you are looking at. See Viewing table data (`docs/user/data-viewer.md`).
- **Redesigned Settings:**
  - Six pages with a search box, and a plain description under every setting.
  - Theme previews and on/off switches.
  - A dot marks anything you changed from the default, with a reset button beside it.
  - **Save** is only offered when there is something to save.

  See Settings and shortcuts (`docs/user/settings.md`).
- **Safer disconnect:** the **Disconnect** button is red and always asks first, naming the connection. Your query consoles come back when you connect again.
- **Friendlier errors:** a view that fails to load (a table, its structure, a source or the jobs list) now shows a clear message in the middle, with what failed and the server's error, instead of a red line at the top.

### Fixed
- **View source** and **Copy DDL** now work for every type, function, procedure, trigger and policy, including in schemas with many objects, where they used to say "has no source text".
- On CockroachDB 25.1 and later, a failed or cancelled import or copy no longer leaves a half-made table behind, and **Replace** no longer leaves the old table deleted.
- SQL copied or exported from SQLite now keeps binary values (blobs) exactly as they are, and binary columns use the grid's binary display formats.

### Internal
- Pixel-art animations (ADR-057): `scripts/make-animations.py` bakes `packaging/icons/saveslot-anim-*-{light,dark}-bg.svg` into frame sheets (`crates/saveslot-app/assets/anim/`, about 85 KB) and timelines (`src/anim/frames.rs`, generated). `anim::art` plays them with a per-element player (`use_keyed_state`) that wakes only when the picture changes, and shows the still frame under `App::reduce_motion`. It replaces `ui::busy_logo`, `ui::welcome_logo` and `ui::logo`, and their twelve PNGs (`make-icons.sh` no longer renders them). `ui::empty_state` no longer takes an icon; new `ui::error_state`. New settings `general.reduce_motion` and `general.splash_screen`; `Screen::Splash` in `AppView`. The README shows the animated splash. `.gitignore` skips Windows `:Zone.Identifier` files. Tests cover every timeline and sheet, the player stepping and stopping, the splash ending by itself and on a key, the setting applying, and *Changes applied* after an apply.
- ADR-056 and `resources.rs` now say what a CPU/memory sample costs: GPUI redraws the views containing the status bar item, so a changed sample redraws the window, at most once every 2 seconds.
- New dependency `sysinfo` `=0.40.5` (`system` feature only) in `saveslot-app`, for SaveSlot's own memory and CPU in the status bar (ADR-056). Only the current process is read, every 2 seconds, on the background executor (`resources.rs`). It adds `objc2-io-kit` on macOS; `THIRD-PARTY-NOTICES.md` is regenerated. Unit tests cover the CPU share and the labels, and check that a real sample sees memory and follows CPU work. A UI test checks that the status bar's monitor samples once connected.
- `SessionHandle::object_source` reads one object's source on demand (the `model_sources` or `model_routines` query of its schema, matched by catalog id; SQLite reads the schema at `Sources`). `source_tab::fetch_source` uses it when the cached model has no text. A conformance test covers PostgreSQL, CockroachDB and SQLite, and a UI test covers an enum in a schema read at `Structure`.
- Status bar rework: the bar moved out of `workspace.rs` into the child module `workspace/status_bar.rs`. `ProfileConnections` keeps the last round trip (`latency`, `check_latency`), measured on connect, reconnect and click, never on a timer (ADR-055). Unit tests cover the latency label, the speed bands and the environment titles. UI tests check that a server connection measures latency and that a local file never does.
- Sidebar rework (`sidebar.rs`): per-kind icons and colour tones, theme colours strengthened for icons (`icon_tint`), detail split into count and note, filter highlights checked for character boundaries, and View options moved into one dropdown menu. Unit tests cover these helpers.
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

[0.7.0]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.7.0
[0.6.0]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.6.0
[0.5.0]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.5.0
[0.4.0]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.4.0
[0.3.0]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.3.0
[0.2.0]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.2.0
[0.1.0-beta.1]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.1.0-beta.1
