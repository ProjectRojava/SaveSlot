# Changelog

All notable changes to SaveSlot are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses [Semantic Versioning](https://semver.org/) (pre-releases while below 1.0).

## [Unreleased]

Phase 11 ("SQL language engine I"), in progress. Groundwork for completion, diagnostics, formatting and guard rails; most of it is not visible in the app yet.

### Changed
- **A cleaner, more consistent interface.** While connected, the title bar now holds the connection (with its environment colour), the database picker and icon buttons for search, new console, shortcuts, light/dark mode, settings and disconnect, so the second header row is gone. Toolbars use icon buttons with tooltips that show the shortcut. The query toolbar is grouped: transaction mode and isolation are in one *Transaction* menu, the row limit, *Stop on error* and hints are in *Run options*, and Commit / Roll back / savepoints appear only while a transaction is open. Result tabs, Output / Problems / Structure and a table's Data / Structure / DDL / Info are underlined tabs with counts. Empty screens (no connections, nothing open, no search match) say what to do next. Controls have small rounded corners, and the interface text is 14 px by default (raise *Interface scale* in Settings for larger text). The connection list has a search box and environment badges. See `docs/user/interface.md`.

- **The connection screen shows the selected connection beside the list:** its address, database, user, how it signs in, TLS mode, route and folder, which server it reached last time (for example *CockroachDB v25.4.1*, so a PostgreSQL profile that points at CockroachDB says so) and when you last connected, with **Connect**, **Edit**, **Duplicate** and **Delete** and their shortcuts. Rows show the environment and read-only marks next to the name and how long ago you last connected, and Up / Down move through the list. **Connect** moved from the toolbar into this panel.

- **Adding and editing a connection happens in a dialog.** **New connection** and **Edit** open a centred form instead of a long column beside the list. You first pick what you connect to (*Server*: PostgreSQL or CockroachDB, or *SQLite file*), can paste a `postgresql://` URL to fill everything in, and then find the settings on tabs: *Connection* (address, sign-in, folder, environment, read-only), *Security* (TLS and certificates), *Proxy* and *Session*. A dot on a tab means it holds settings beyond the defaults. Host and port, and database and user, sit side by side; the environment is a row of coloured chips. The test result and any error stay in view at the bottom, whichever tab is open. A pasted URL stays on screen in place of the box, coloured by part with the password masked, and the fields it filled carry a dot in the same colour until you change them, so you can see where each part went. A URL for this machine (`localhost`, `127.0.0.1`, `::1`) sets the environment to *Dev* unless you already picked one. A server connection without a name is named after its host. Closing a form with unsaved changes (Esc, Cancel, the close button or a click outside) asks before discarding them.
- **Deleting a connection says what goes.** The confirmation names the connection and its address or file, says the saved password goes with it and the database itself is not touched, and its *Delete* button is red.

- **A cleaner cell editor.** Editing a cell no longer draws a second, clipped box inside the cell: the text stays where it was, in the same size. A NULL shows as a placeholder, an expand button (or Shift+Enter) carries the edit into the full editor, and the status bar shows the column, its type and the editor's keys. Clicking elsewhere commits; switching apps does not.

- **Clearer empty tables and filters in the data tab.** An empty table says *No rows yet* and offers **Add a row** when it can be edited; a filter that matches nothing names the filter and offers **Clear filter**. In the explorer, row-level security is a shield icon with a tooltip instead of an *RLS on* label on every row.

- **New pixel-art icon and logo.** The app icon (taskbar, launcher, installer, `.deb`) is a stack of save slots; the logo shows on the welcome screen (with its cursor blinking) and in *About*, in a light and a dark variant that follow the theme. While SaveSlot works, the logo's cursor blinks instead of a spinner: in the *Connecting to…* bar, while a table opens or its structure, source, sizes or the server's jobs are read, and in the query toolbar while statements run. The small spinners in the explorer tree and under the grid stay. On Linux the window now identifies itself as `saveslot`, so the taskbar picks up the installed icon. See `packaging/icons/README.md`.

### Removed
- The *Async demo* button on the connection screen (a leftover developer check).

### Added
- **Copy connection string.** The connection panel (and the right-click menu) has a *Copy connection string* button that puts a `postgresql://` URL on the clipboard with `<password>` in place of the password, so it is safe to share or paste into other tools. The real password is never read.

- **SQL parser** (`saveslot-sql`): a lossless, error-tolerant parser for PostgreSQL, CockroachDB and SQLite. It covers queries, expressions, DML, DDL, transactions and session statements, plus dialect syntax (`UPSERT`, `AS OF SYSTEM TIME`, `PRAGMA`, `INSERT OR`, backtick and bracket quoting). Half-typed text still yields a usable tree, and statements it does not know stay intact.
- **Semantic analysis** (`saveslot-lang`): names resolve against the loaded object model (aliases, CTEs, `LATERAL`, subqueries, `USING`, `search_path`, tables the script itself creates), with basic expression types and statement classification (read, write, DDL, transaction, session). `DELETE`/`UPDATE` without a real `WHERE`, and data-modifying CTEs, are recognised as writes.

- **Completion engine** (`saveslot-lang`): suggestions for keywords, tables, columns, functions and joins at any caret position, including in half-typed statements. After `JOIN` it proposes whole clauses from foreign keys (`customers c ON c.id = o.customer_id`), after `ON` the matching condition, and it expands `*`, lists `INSERT` columns and `VALUES` placeholders, and offers `GROUP BY` items. It also provides parameter info for function calls and column-name hints for `INSERT … VALUES`. Not shown in the editor yet; that comes with the editor integration.

- **Diagnostics and navigation data** (`saveslot-lang`): messages for syntax errors, tables and columns that do not exist and ambiguous columns, semantic colours (tables, views, columns, aliases, with-queries, functions, parameters, unresolved names), go-to-declaration targets and hover text. Names the model has not loaded are never reported. Not shown in the editor yet.

- **SQL formatter** (`saveslot-lang`): lays out queries, DML and `CREATE TABLE` clause by clause with one item per line when a clause is too long, keeps every comment where it was and leaves unknown statements, psql lines and dollar-quoted bodies untouched. Style comes from `code-style.toml` (keyword, identifier and function case, indent, comma and `AND`/`OR` position, width, alias and `=` alignment, wrap rules). See `docs/user/formatting.md`. Not available in the editor yet.

- **Guard rails:** on PROD connections SaveSlot asks before `UPDATE`/`DELETE` without a real `WHERE`, `TRUNCATE`, `DROP`, schema changes and statements it does not understand. Rules per environment tag (`allow`, `confirm`, `block`) live in the `[guard]` table of `settings.toml`. **Run in transaction and roll back** (Ctrl+Alt+Shift+Enter) shows what a script would do and leaves the data unchanged. See `docs/user/guard-rails.md`.

- **Query parameters:** `:name`, `?`, `$1` and `${name}` in a script now ask for values when you run it. Values are sent to the server as bound parameters, never pasted into the SQL (a value like `1; DROP TABLE t` stays a value); the dialog guesses each type from the column it is compared with, remembers the last values per console (never for names like `password` or `token`) and offers NULL. `${name}` pastes text and shows the final statement first. Which notations a dialect recognises is set in `[parameters]` of `settings.toml`. See `docs/user/query-parameters.md`.

- **Editor language support (first part):** the SQL editor now underlines syntax errors, unknown tables and columns and ambiguous columns, completes keywords, tables, columns, functions and joins (Ctrl/Cmd+Space, or as you type), shows what a name is on hover, and formats the selection or the whole script with Alt+L. Not yet: highlighting by meaning, parameter info, go to declaration, Problems and Structure panels, folding. See `docs/user/sql-editor.md`.

- **Execution:** result tabs can be pinned (they survive the next run), renamed, closed, or closed all but one. The Messages tab is now **Output**: a timeline of every statement across runs with time, duration, rows and outcome, and a click on an entry jumps to the statement or to the error position. PostgreSQL and CockroachDB consoles have a schema selector that runs `SET search_path`. New consoles are called `console 1`, `console 2`, ….

- **Editor language support (second part):** names are coloured by what they are (tables, views, columns, aliases, with-queries, functions, parameters); a line under the editor shows the parameters of the function you are typing or the column of the `INSERT … VALUES` value under the cursor; Go to declaration (Ctrl/Cmd+B or Ctrl/Cmd+click) jumps to an alias or with-query, or opens the table or view; **Problems** and **Structure** tabs list the underlines and the statements, with their with-queries and subqueries, of the script; multi-line statements, subqueries and `$$` bodies can be folded. New editing commands: extend/shrink selection (Alt+Up/Down), comment lines or block, duplicate line, move statement, join lines, change case, and **Run inner query** (Ctrl/Cmd+Alt+I) for the subquery or with-query under the cursor. Closing a console that still holds a script now asks first. See `docs/user/sql-editor.md`.

- **Parser:** CockroachDB's `:::` type annotation (`1:::INT`, `ARRAY[]:::INT4[]`) now parses and formats instead of being reported as a syntax error.

### Fixed
- **CockroachDB tables could be read-only for no reason.** Describing a table called `pg_relation_size()`, which some CockroachDB clusters (for example on CockroachDB Cloud) do not have, so every table there showed as read-only. SaveSlot no longer asks CockroachDB for index sizes, which it never reported anyway.
- Opening the cell editor on a NULL and pressing Enter without typing no longer turns the NULL into an empty string; an untouched edit is no change.
- A cell editor left open no longer disappears without a trace when you double-click another cell or click elsewhere: what you typed is kept as a pending change.
- A table SaveSlot could not describe no longer claims its definition is "still loading" forever: the read-only line now gives the server's error and a **Retry** button.
- The icon of an empty table no longer overlaps the column headers and its message.
- Pressing Enter after pasting a connection URL into the connection form applies the URL instead of also connecting the profile selected in the list.

### Changed
- Pasting a connection URL into the connection form fills the fields immediately; no Enter needed. A URL you type is still applied on Enter.
- Read-only connections now refuse writes, schema changes and anything that could lift read-only mode (such as `BEGIN READ WRITE`) before sending them, with a clear message, instead of relying on the server alone.
- After a schema change the explorer marks only the schemas the statement touched as stale, instead of the whole database.
- Ctrl/Cmd+Enter on a blank line between two statements now runs the one before it (it used to run the next one).
- Run-at-caret and run-all take statement boundaries from the new parser; behaviour is unchanged, and the old splitter is gone.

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

[0.3.0]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.3.0
[0.2.0]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.2.0
[0.1.0-beta.1]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.1.0-beta.1
