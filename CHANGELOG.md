# Changelog

All notable changes to SaveSlot are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses [Semantic Versioning](https://semver.org/) (pre-releases while below 1.0).

## [Unreleased]

### Added

- macOS: download SaveSlot as a disk image (`.dmg`) and drag it to Applications.
- Open DuckDB files, or a DuckDB database in memory: browse, edit and query them.
- DuckDB: the grid knows each column's type, so numbers line up and add up in the selection totals, and dates and choice columns get their own editors.
- DuckDB: lists, structs and maps are edited in the value editor, which refuses text DuckDB cannot read and says why.
- DuckDB: query results are read-only, and the line above them says why and where to edit the rows.
- DuckDB: import files, copy tables into it and generate test data. A row it refuses stops the load; DuckDB cannot skip it.
- DuckDB: a number column made by an import or a copy refuses values it would round, instead of rounding them.

### Changed

- The source of a function, procedure, trigger or rule has an **Edit…** button, so the editor and **Record run…** are one click away.
- Notices appear in the lower right, clear of the toolbar and tabs.
- The menu and the shortcut list say **New query console**, as the button does.

### Fixed

- Putting a true/false cell back to its stored value no longer leaves a pending change.
- SQLite: setting a true/false cell stores 1 or 0. Before, it stored text that SQLite reads as false; set such cells again to repair them.
- SQLite: importing true/false values into a new table creates a `BOOLEAN` column and stores 1 or 0. Before, it stored text that SQLite reads as false; import such tables again.
- A long reason for a failed connection wraps inside the connections window instead of being cut off.
- Pressing Enter or F2 while editing a cell in a table keeps what you typed, instead of putting the old value back.
- **Commit and close** keeps the tab open when the commit fails or is not confirmed, and says so. Before, the changes could be lost without a word.
- When SaveSlot asks about an open transaction, Enter cancels instead of rolling back.
- A transaction that has already failed is no longer offered **Commit and close**.
- The results of **Run in transaction and roll back** say **rolled back**, instead of looking like a real change.
- When a connection requires TLS and the server has none, the error's headline says so.
- A table keeps its row estimate, and scrolls through all its rows, after you clear a filter.
- Sorting with `NULLS FIRST` or `NULLS LAST` says these are not supported, instead of blaming `ASC` or `DESC`.
- Notices about one connection go away when you disconnect.
- Screen readers announce the connections and folders in the list, the fields of the connection form by their names, and the tab close buttons.
- Query history and console drafts are written into `saveslot.db` when you quit, so a copy of that file holds them.
- A long error message wraps instead of running off the window.
- A result with one row is labelled "1 row", not "1 rows".
- Typing in a table's **ORDER BY** field with a cell selected stays in the field, instead of jumping into the cell.
- The **ORDER BY** field suggests only column names, `ASC` and `DESC`, which are all it accepts.

### Internal

- A DuckDB edit test no longer fails on a slow build machine.
- Tests for the findings of the 0.10.0 check.
- ADR-108: when a tab with an open transaction closes.
- Results of checking 0.10.0 in a real window, with what was not run (`docs/testing/results-0.10.0.md`).
- v0.11 plan: added loading more rows of a result, and corrected the criteria for opening newer files and for upgrading from 0.10.
- v0.11 plan: signed builds for macOS, Windows and Linux, and the macOS disk image (phase 21a).
- v0.11 plan: the first of five build plans for DuckDB (phase 19), with what a trial of DuckDB 2.0.1 showed.
- Spikes S27 and S28 try DuckDB 2.0.1 as an engine, and ADR-109 sets out how SaveSlot uses it.
- DuckDB is a known engine: its profile, capabilities and SQL. Nothing connects to it yet, and `connections.toml` only takes its newer format (3) once it holds a DuckDB profile.
- New crate `saveslot-duckdb` (`duckdb` 1.20001.0, built from source): one open database per file, shared by its sessions, which never download or load extensions, hold read-only sessions to reading and refuse statements that read an open database file. It runs, streams, times out and cancels statements, with every value as DuckDB writes it, and applies edits and schema changes in one transaction. The `.deb` now asks for `libstdc++6` and `libgcc-s1`.
- DuckDB connections open, with the explorer, queries and edits, and pass the shared driver tests. A schema is read in one pass, and a script that continues after errors is refused as one transaction, as DuckDB has no savepoints.
- The connection form offers DuckDB with its own icon (ADR-088), and only offers recent files the chosen database can open. SQLite and DuckDB sessions share one loop. The status bar leaves out **Local file** for a database in memory.
- Updated `zbus` (to 5.19.3 and 6.12.0) and `zvariant` (to 5.15.2), which fix RUSTSEC-2026-0740, RUSTSEC-2026-0741 and RUSTSEC-2026-0752 (Linux).
- The long connection error test stays within Windows' path rules.
- The completion timing test allows for a slow CI runner.
- The refusal of statements that read an open DuckDB file, and its tests, handle Windows paths.

## [0.10.0] - 2026-12-29

SaveSlot 0.10 is about fitting in: bring your connections from another tool, keep its shortcuts, run your own programs, and take your setup to another computer. It also compares databases with folders of SQL files, steps through PL/pgSQL functions, and makes schema compare safer.

**Before you update:** SaveSlot 0.9 cannot read connections saved by this version. If you go back, 0.9 renames the file, which is kept, and starts with an empty list. It also cannot open model snapshots saved by this version; this version opens those of 0.9.

**Check old scripts:** a schema compare script made with 0.7.0 to 0.9.0 could delete things you had not ticked, such as a column or partition with its data, a constraint or a key. Check such scripts before you run them, or make them again.

### Added

- **Import connections** from DBeaver, DataGrip and Beekeeper Studio. You see what was found and what does not come along before anything is saved. Passwords are never read; SaveSlot asks when you connect.
- **Keymaps:** choose shortcuts in the style of SaveSlot, DataGrip or VS Code in Settings → Keymap, and change any of them by pressing the keys. SaveSlot tells you what else uses them.
- **Run configurations:** save how you run a script (data source, database, schema, transaction mode and parameter values), then run it again from the title bar or search. Keep it on this computer or share it in the workspace; passwords and tokens are never saved.
- **DDL folders:** open a folder of `.sql` files as a data source to browse it, write SQL against it and compare it with a database. Nothing in it runs.
- **Record a PL/pgSQL run (PostgreSQL):** run a function once, then step through it forwards and backwards with breakpoints, variables and the call stack. Nothing to install on the server, and everything the run did is undone.
- **External tools:** run your own programs on the file, selection or data source in front of you. Set them up in Settings → External tools.
- **Export and import settings:** take your settings, shortcuts, themes, templates, tools and connections to another computer in one file, without passwords. An import shows what it would change and never deletes anything of yours.
- Two themes with high contrast, and your own **SQL colours** in Settings → Editor. Your own theme files show as soon as you save them.
- PostgreSQL 19 and MariaDB 12.3 are supported. The editor knows PostgreSQL's new `ON CONFLICT … DO SELECT` and `IGNORE NULLS`, and says so when your server is too old for them.
- When a newer version of SaveSlot saved your files, SaveSlot now stops and tells you which version you need. It changes nothing.
- SaveSlot warns you when it cannot keep the text of your consoles and unsaved files for the next start, so you can save it first.

### Changed

- PostgreSQL: importing a file and copying rows into a table is more than twice as fast.
- Large query results take less memory.
- PostgreSQL and CockroachDB: with the log level `debug`, SaveSlot no longer writes the statements you run and their values to the log.
- Your own shortcuts are now in `keymap.toml`, and SaveSlot moves the ones you have there. Each now works only where its command does, so it no longer takes a key away from typing.
- Shortcuts: on macOS, Replace is now Cmd+Alt+F. On Windows and Linux, query history is now Ctrl+Alt+H, and Replace keeps Ctrl+H.
- Questions such as "Discard your changes?": Enter now presses the button that has the focus, which is Cancel at first. Press Tab, then Enter, to confirm.
- Schema compare is easier to read: it says which side the script changes, groups the changes by kind of object, and lists files it could not read.
- Theme set to System: SaveSlot now changes between light and dark when your system does. It tells you when the theme you chose is missing.
- Some commands in Find action have clearer names, such as "Show file history" and "Toggle query history".
- Search no longer lists long names that only happen to have your letters somewhere: they now have to start at the beginning of a word.

### Fixed

- **Schema compare makes only the changes you tick.** Ticking a change also ticks what it needs. If a script would delete something else, SaveSlot writes none and says what to tick.
- Schema compare no longer loses triggers, indexes, privileges or comments when a view, a materialized view or a partition is replaced, and names tables in other schemas that would lose data.
- Schema compare finds a changed constraint, key or unique index also when it has another name, and never drops it without its new version.
- PostgreSQL: dropping a column no longer deletes it, with its data, from the tables that inherit from that table (`INHERITS`).
- MySQL and MariaDB: schema compare scripts no longer stop halfway at foreign keys and their indexes.
- SQLite: schema compare and the table dialog show whether a key column can hold NULL, keep triggers, and no longer replace NULLs in an `INTEGER PRIMARY KEY DESC` column. A snapshot from an older version can show this as a difference.
- CockroachDB, MySQL and MariaDB: renaming a column of a unique key in the table dialog keeps the key's index as it was.
- CockroachDB: SaveSlot tells you before running a change when the server cannot change a column's type, and what to do instead.
- CockroachDB: stopping a statement no longer sometimes stops the next one too.
- MySQL and MariaDB: choosing a schema in the SQL editor works, and a file mapped to a schema runs in it. Before, SaveSlot said it was set, but the file ran in the old one.
- A file mapped to a schema does not run when that schema cannot be set. SaveSlot shows why.
- MySQL: schemas load again on the newest MySQL 9 releases.
- PostgreSQL and CockroachDB: loading a schema no longer fails when someone drops a table or a function at that moment.
- MySQL and MariaDB: connecting through a proxy works on a connection without TLS.
- MySQL: importing or copying rows into a MyISAM table works on servers with GTID checks, which newer MySQL 9 releases have. Before, only the first row arrived.
- Workspaces: saving a second data source no longer damages the workspace file, and one that this version cannot read is left out by name.
- Workspaces: a web address with a key in it, such as `?apikey=…`, is refused like one with a password. A parameter named like a password or a key (`:key`, `:pin`, `:access_key`) is hidden while you type and never remembered or saved.
- The editor no longer shows false problems for `INSERT` statements ("Column is ambiguous") and for some PL/pgSQL functions.
- Formatting keeps a comment behind a comma or an opening bracket on its line, no longer adds empty lines to an unfinished query, and no longer changes minus signs before a comment (MySQL and MariaDB) or names in backticks (SQLite).
- Extractor templates: `quote_ident` uses backticks on MySQL and MariaDB, and `csv_escape` accepts `delimiter=";"` as documented.
- Dump and restore: a message with characters that are not valid text no longer stops the program halfway.
- MySQL, MariaDB and SQLite: editing a table no longer asks you to confirm again when only an unrelated table, view or trigger changed.
- After you discard edits in a query result, disconnecting or closing the tab no longer asks about them again.
- Shortcuts that did nothing now work: folding and unfolding everything and block comments (macOS and Linux), "Go to file" in the SQL editor, and an action you choose with Enter in the search. They keep working when the part of the window you were in goes away.
- Tooltips, hints and filter fields show the shortcuts that are really in use.
- Your own themes: buttons can be read when the theme names no colour for their text, and nothing of the theme before stays behind.
- Screen readers now read every field name in forms and dialogs, and every row of lists such as sessions, jobs and search results. The connection list and the explorer are not read yet.
- Comparing two texts: long lines wrap, and the right side lines up under its heading.
- Linux: another program can no longer cut SaveSlot off from the keychain and file dialogs until a restart.
- Docs: the rule names in the table on the Inspections page now lead to their descriptions.

### Internal

- Version 0.10.0, without a release candidate before it (`docs/phases/v0.10/phase-18-release.md`).
- The README says when paging is slow: far jumps, and tables and views without a key.
- The test of default privileges cleans up after a run that was interrupted.
- Design and build plan for loading more rows of a query result, planned for v0.11 (`docs/superpowers/specs/2026-12-29-load-more-results-design.md`).
- Design, mockup and build plan for the website, planned for v0.11: a landing page with a table to try, and the user docs built with mdBook (`docs/superpowers/specs/2026-12-28-website-design.md`).
- CI tests macOS on an Intel runner, because jobs for Apple silicon runners were often cancelled before they started. Release builds stay on Apple silicon.
- `scripts/trim-target.sh` caps `target/` at 40 GB, and runs when a Claude Code agent finishes.
- Performance of v0.10 against every budget, with the two that led to a faster or smaller result, and a new budget for CSV imports: three times as long as `psql \copy` (`docs/perf/v0.10.md`). Making them faster is a priority for v0.11 (phase 21.5). `measure_tests.rs`, `soak_tests.rs` and `import_perf.rs` measure what had no number; `--perf` also times the start and the tree.
- Security review of what is new in v0.10, with its findings fixed: secret parameter names, names a tool could take for an option, statements in debug logs, and what an import shows and leaves alone.
- ADR-107: what stays stable from v0.10 (files, action names, extractor templates, flags). Example files of v0.10 of every kind and a list of action names are now tests. On Windows the test gives the example run a path with a drive.
- Updated dependencies. SaveSlot is built with one TLS library (`ring`) only, map tiles included. `zbus` 5.19.1 fixes RUSTSEC-2026-0724 (Linux).
- The late-cancel tests open their sessions one at a time: CockroachDB can give sessions opened at the same instant the same cancel key (ADR-099).
- The plan for the v0.10 release (phase 18) covers what exists today. Signing, automatic updates, package managers and the documentation site move to a later version.
- Reworked after a look at every v0.10 screen: problems of a DDL folder, the Keymap page and its box, the **Run** menu, connection import, settings export and import, recorded runs, edited cells in high contrast and the quit question. `ui.rs` has the shared pieces: `panel`, `rows`, `message`, `segments`, `key_caps`.
- Recorded runs: the decision (ADR-106), the copy in `saveslot-lang::recording`, the stepping in `saveslot-core::recording`, the run in `saveslot-pg::record`. The weekly check runs them on PostgreSQL 14 to 19.
- Small points from the reviews of phases 17k and 17l: exact text in an import's "Look at these first", unknown keys inside a connection are named, Windows finds tools with a dot in their name and has tests that run one, breakpoints beside blank lines, scrolling a recording's lists by keyboard, and a speed test for long routines.
- Design and build plan for recording a PL/pgSQL run and stepping through it, instead of a debugger that needs a server extension (`docs/superpowers/specs/2026-12-27-routine-recording-design.md`, `docs/superpowers/plans/2026-12-27-routine-recording.md`).
- Design, build plan and decisions (ADR-104, ADR-105) for external tools and the settings archive (`docs/superpowers/specs/2026-12-26-external-tools-and-settings-archive-design.md`).
- External tools and the archive are in `saveslot-core::external_tool` and `saveslot-core::archive`; `saveslot-store::archive` compares and writes. Workspaces and the archive share one list of what a foreign connection may not bring unseen (`saveslot-core::careful`).
- Draft plan for v0.12: SSH tunnels, cloud sign-in and a live server overview (`docs/phases/v0.12/`).
- Design and build plan for run configurations (`docs/superpowers/specs/2026-12-26-run-configurations-design.md`), the decision (ADR-101) and the user pages.
- Design and build plan for run configurations that keep their own script (`docs/superpowers/specs/2026-12-26-run-configuration-scripts-design.md`).
- Run configurations no longer name consoles (`Script::Console` is gone, ADR-101). An entry of a development build that does is listed without a script.
- Run configurations: the model, the file form and the rules for shared ones in `saveslot-core::run_config`, the two `run.toml` files, the list with what is wrong with each entry, a tab that runs with their settings, the way there from the main window, the title bar menu, search entries and commands, and the edit dialog. Tests run one on a second machine and compare a run with one by hand on every server.
- Design, build plan and decision (ADR-103) for high-contrast themes, live theme files and own SQL colours (`docs/superpowers/specs/2026-12-26-themes-design.md`).
- Every tint, environment colour and folder colour comes from `theme::tint`, `theme::env_color` and `theme::folder_color`, and every faded border from `theme::edge`, which keep the high-contrast themes readable. Tests check their contrast.
- Design and build plan for importing connections from DBeaver, DataGrip and Beekeeper Studio (`docs/superpowers/specs/2026-12-26-import-connections-design.md`).
- ADR-102: how connections of other tools are imported. `saveslot-core::foreign` reads the formats, `saveslot-store::foreign` finds the files. `saveslot-core` now depends on `roxmltree`, which was already built.
- Windows: a test of the DataGrip import compares paths as paths.
- CockroachDB: a schema read that meets a function being dropped now pauses between its attempts (ADR-095). On a slow disk, five quick ones were not enough, which failed CI once.
- Git ignores the `.DS_Store` files that Finder writes on macOS.
- Run button in the title bar: a double-click no longer also resizes the window.
- Run configurations dialog: Enter presses the button that has the focus. The dialog took it for Save, so **Cancel** saved and **Save and run** did not run.
- Design and build plan for keymaps (`docs/superpowers/specs/2026-12-26-keymaps-design.md`), the decision (ADR-100) and the user page (`docs/user/customization.md`), whose tables a test compares with the presets.
- Keymaps: areas, commands, key sequences, the file form and the table of shortcuts in `saveslot-core::keymap`. The app makes all its shortcuts from that table, and tests compare it with what GPUI runs.
- Vendored `Kbd` shows every step of a shortcut (ADR-013).
- The code passes clippy on Windows again: an import that only a Unix test uses is now Unix-only.
- Docs: what schema compare does not name with `INHERITS` and partitions, a CockroachDB table with indexes inside, and what changing a shared DDL folder does.
- ADR-099: a CockroachDB cancel can arrive after its connection closed. Tests use a relay that delivers it late.
- The object model (version 7) holds what is below each PostgreSQL table in any schema, and version 6 is still read (ADR-098).
- UI tests fail when two labels on screen share an id, which also made debug builds panic while a screen reader was connected.
- Live and unit tests for the index behind a foreign key that stays, moves or goes, on MySQL and MariaDB (ADR-083).
- Tests for which workspace files are written over at format 2 and 3.
- DDL folders, from the final review: files other than `.sql` do not cause a read, a folder shows its dialect's icon, and compare refuses a relative path and says what to do about another schema.
- DDL folders, SQLite: only a table or view, not a trigger, gives a foreign key the spelling of its table.
- DDL folders (ADR-097): a session without a server that refuses to run anything, one `RUNS_STATEMENTS` capability, and one folder reader shared with schema compare that says where each object is defined.
- DDL folders are saved in `connections.toml` (now version 2) and `workspace.toml` (format 2 only when it holds one). Design and plan are in `docs/superpowers/`.
- Release notes on GitHub leave out the changelog's Internal section.
- `CLAUDE.md`: changelog entries are short, written for the end user, and link the related GitHub issue.
- Design and build plan for newer files and weekly tests (`docs/superpowers/specs/2026-12-24-newer-files-and-weekly-tests-design.md`).
- The slow CI checks run weekly (`weekly.yml`) instead of nightly, and test each PostgreSQL and CockroachDB version once.
- Tests open real files from every release since 0.3 and check that nothing is lost.
- Local files now record which release first reads their format (`needs`). A file in a newer format is never renamed or overwritten.
- Every pull request compares 8 random schema pairs on PostgreSQL 15 to 18 and CockroachDB.
- v0.10 plan: the unfinished part of Phase 17 (17f–17l) moved to `docs/phases/v0.10/`.
- ADR-095: a catalog read is repeated when an object was dropped while it ran.
- The tests with a fake `pg_dump` and `psql` no longer fail now and then on Linux.
- The code passes the stricter lints of Rust 1.101, which CI now uses.
- The fuzz job runs again; it was built with stable Rust, which cannot fuzz.
- The explain and search cancel tests no longer fail now and then.
- ADR-068: every migration script is checked for what it would delete without a tick, and property tests run randomly ticked scripts on SQLite and PostgreSQL.
- Integration and weekly tests: PostgreSQL 19 and MariaDB 12.3. The weekly fuzz run has a job per target, with new targets for the keymap and for files from other tools; the parser and formatter targets cover MySQL and MariaDB.
- A scripted run of two hours checks that memory and open files stay flat (`soak_tests.rs`), and a property test reads any theme file.
- User pages read against the app, with a new page for people who come from another tool. This section was shortened from 130 entries.

## [0.9.0] - 2026-12-24

Workspaces for your SQL files, much more for MySQL and MariaDB, and a filter bar that helps while you type.

### Added

- **Guided filter bar**: after a column, it suggests the comparisons that suit it (`=`, `LIKE`, `IS NULL`, …). It also shows an example from your table and has a **Clear filter** button. ([#17](https://github.com/ProjectRojava/SaveSlot/issues/17))
- **Clickable foreign keys**: they look like links. Ctrl+click (Cmd+click on macOS) opens the linked row. A normal click still just selects the cell. ([#16](https://github.com/ProjectRojava/SaveSlot/issues/16))
- **Workspaces**: open a folder as a SQL project and share its settings with your team. Passwords stay on your own computer. See `docs/user/workspaces.md`.
- **Files window** (Alt+1): create, rename, move and delete your project's files. Deleted files go to the trash.
- **SQL files**: save with Ctrl+S, or "save as" with Ctrl+Alt+S. Unsaved text survives a restart, and you are asked before a change made elsewhere is overwritten.
- **Link a file or folder to a database**, so its SQL does not run against the wrong connection.
- **Go to file** (Ctrl+Shift+N) and **Go to symbol** (Ctrl+Alt+Shift+N).
- **Find usages and rename** across all SQL files in a workspace.
- **Bookmarks**: F11 adds one, Shift+F11 lists them.
- **Local history**: compare and restore earlier versions of files and consoles, even deleted files.
- **Git status**: see changed files, changed lines and the current branch. It only reads your repository.
- **Database icons**: each database type has its own icon, and the status bar is tinted to match.
- **MySQL and MariaDB** can now do much more:
  - Import, copy and generate test data.
  - Export rows as SQL and run SQL files.
  - Back up and restore (needs the MySQL or MariaDB command-line tools).
  - Explain query plans, with tips on slow spots.
  - Watch activity, locks and server settings.
  - Manage users, roles and permissions.
  - Analyze, optimize, check and repair tables.
  - See `docs/user/mysql-mariadb.md` for what works.

### Changed

- Buttons that delete, discard, disconnect or stop something are now red.
- The filter bar says how to fix text without quotes and column names that need them. ([#17](https://github.com/ProjectRojava/SaveSlot/issues/17))
- The filter bar no longer suggests words that cannot work in a filter, such as `GROUP BY`.
- **Clear filter** asks before it discards pending changes.

### Fixed

- **macOS**: the app was reported as "damaged" and would not open. On first start, choose **Open Anyway** in System Settings → Privacy & Security. If an older download still fails, download it again.
- A failed connection now shows the real reason, such as a wrong password.
- Cancelling a slow action no longer cancels the next one too.
- PostgreSQL and CockroachDB: a lost connection is now always shown as lost.
- Pasting a connection string without a password no longer makes you enter one when you connect.
- An empty result no longer shows an icon over its message.
- The hint under the filter bar no longer disappears when you press Enter.
- The footer no longer keeps saying "Fetching" after a filter or sort fails.
- Enter now applies a finished filter such as `name IS NULL` or `active = true`; before, it only closed the list of suggestions.
- MySQL and MariaDB: the filter and ORDER BY bars suggest your table's columns and point out unknown ones.
- CockroachDB: removed a "Maintenance…" option that did nothing.
- MySQL and MariaDB: the object tree now opens and shows your databases.
- MySQL and MariaDB: **Info and sizes** works again.
- MariaDB: accounts that sign in with `ed25519` are no longer refused now and then despite the right password.
- MySQL and MariaDB: "Select top rows", export and copy no longer produce SQL with the wrong quotes.

### Internal

- ADR-090: how a connection error is chosen when a host has several addresses.
- ADR-091: the packaging script signs the macOS app bundle ad hoc and verifies it.
- ADR-092: a session holds new statements back until a cancel has finished.
- ADR-093: foreign-key values are links followed with a modified click, not a button in each cell ([#16](https://github.com/ProjectRojava/SaveSlot/issues/16)).
- ADR-094: `mysql_common` 0.37.3 is vendored with the `ed25519` login fix of 0.38.2, until a released `mysql_async` has it.
- Four tests that assumed Linux or a slower computer now pass on macOS too: search shortcuts (Cmd instead of Ctrl), certificate name checks (PostgreSQL, and the MySQL and MariaDB one like it), the MySQL socket file and the SQLite timing test.
- The MySQL and MariaDB lock test no longer fails now and then (it polled faster than MariaDB refreshes its lock tables).
- The PostGIS test server starts on Apple Silicon and other arm64 machines (its image exists for amd64 only, so it runs emulated).
- CI fixes: the MySQL grammar fixtures keep LF line ends on Windows, the MySQL test servers allow stored functions, the read-only Git test no longer trips over git's own background maintenance, the submodule test gives git a Windows path it understands, and the file-watcher test waits until macOS has reported a change for the last time. CI now runs every test binary even after one fails.
- The application window's code is now `main_window` (it was `workspace`); the name belongs to the new feature. New dependencies: `trash` 5.4.2 (files go to the system trash; it brings `urlencoding` on Linux) and `sha2`.
- The version is now 0.9.0. The README, the Linux package and menu entry, and the issue forms name MySQL, MariaDB and SQLite, and the README no longer lists limits that are gone.
- The third-party notices are up to date. `scripts/gen-notices.py` now writes the Pixelarticons and Departure Mono licences too; running it used to drop them.
- Design, implementation plan and tests (`filter_bar_ui_tests`) for the guided filter bar: operator suggestions, an example, clearer errors and a clear button ([#17](https://github.com/ProjectRojava/SaveSlot/issues/17)).
- Implementation plan for Phase 17 subphases 17b to 17e (workspaces and files, local history, file index and bookmarks, read-only Git).
- Read-only Git uses `gix` 0.90.0 (a new dependency tree) and never reads configuration from the repository itself; ADR-089 records how phases 17b to 17e were built. The file index uses `notify` 9.0.0.
- A seeded MySQL 8.4 image for trying SaveSlot by hand (`dev/seed-mysql`, Compose service `mysql-seeded`).

- MySQL and MariaDB (16h): the DDL reader understands their spelling (backticks, `KEY`, `UNIQUE KEY`, `AUTO_INCREMENT`, table options, `USE`, `DROP` of triggers, events and indexes, routines wrapped in `DELIMITER`), so a folder of `.sql` files or a dump compares with a live database; what it does not read (partitions, `LIKE`/`AS SELECT`, an inline `REFERENCES` the server ignores, an invisible index) is reported with file and line. Random schemas written by the generator read back as themselves on both servers, and a folder compared with the database it made shows no difference but the server's rewrite of a view.
- MySQL and MariaDB (16h): the random-schema property test (`ddl_property`) and the kind tests (`ddl_kinds`, `table_draft`, `table_form_read`, `drop`) run on MySQL and MariaDB with a private database each. They found a unique key read as a different thing than a unique index (now one thing in the compare), MariaDB's schema-qualified trigger text, and indexes the servers cannot have (a partial index, `INCLUDE`, `NULLS NOT DISTINCT` are now refused instead of written without their meaning); the table dialog refuses to rename a table or column a view or trigger reads, and drops and re-adds a check that reads a renamed column.
- MySQL and MariaDB (16h): the table dialog offers engine, character set, collation, row format and the first `AUTO_INCREMENT` value, per-column unsigned, auto-increment, invisible and on-update, and the `ALGORITHM` and `LOCK` of the `ALTER TABLE` for a table that exists (the server's refusal reaches the user unchanged); each control follows a capability (`TABLE_OPTIONS`, `AUTO_INCREMENT`, `INVISIBLE_COLUMNS`, `ONLINE_DDL_OPTIONS`), and a column is renamed with `RENAME COLUMN`, or with `CHANGE` on servers without it (`RENAME_COLUMN`, set from the server version). The table form reads a MySQL or MariaDB schema.
- MySQL and MariaDB (16h): a schema change runs statement by statement (their DDL commits by itself); a failure part-way reports how many statements stay applied and never retries after a lost connection, and the preview of every dialog says so before anything runs (`partial_failure_notice`). An all-or-nothing request is refused with a typed error naming `TRANSACTIONAL_DDL`.
- MySQL and MariaDB (16h): the schema compare reads two servers' spellings as one: `int(11)`, `INTEGER` and `int`, `bool` and `tinyint(1)`, `NOW()` and `CURRENT_TIMESTAMP`, a default of `NULL` and none, backticks around plain names, `NO ACTION` and `RESTRICT`, an unsaid charset or collation and the database's own; `AUTO_INCREMENT` counters are not compared. Everything that changes in one table is one `ALTER TABLE` (drops first, then changes, adds, options), a column added in the middle keeps its place, a new default alone is `SET DEFAULT`, and a generated column that cannot change in place is dropped and added again together with the keys and checks that read it.
- MySQL and MariaDB (16h): the schema tools write MySQL and MariaDB DDL: tables with engine, charset, collation, row format, `AUTO_INCREMENT` and comment; columns with `UNSIGNED`, `AUTO_INCREMENT`, `ON UPDATE`, generated, invisible and per-column collation; keys, prefix, descending, expression, fulltext, spatial and hash indexes; foreign keys with actions; checks (`NOT ENFORCED` on MySQL); views, routines, triggers and events from their `SHOW CREATE` text, named by schema; MariaDB sequences. A column now remembers its `ON UPDATE` expression (`Column.on_update`, model version 6), and the schema diff compares events. A script wraps a body that has semicolons of its own in `DELIMITER` lines (`SchemaStatement::script`).
- MySQL and MariaDB (16g): completion over a thousand-table model (always) and the ten-thousand-table model (on demand, release build) is gated at the PostgreSQL budget of 50 ms (`saveslot-lang` `perf_gates`), and `model_mysql_perf` measures it over a real loaded server. `saveslot-conformance` now has `saveslot-lang` as a dev-dependency (tests only).
- MySQL and MariaDB (16g): completion offers table options after `CREATE TABLE (…)`, index hints and their index names, the target's columns after `ON DUPLICATE KEY UPDATE`, JSON path shapes after `->`/`->>`, and backtick quoting; three inspections (`implicit-commit-in-transaction`, `non-aggregated-column`, `unsupported-syntax-for-version`) join the registry; `group-by-missing`, `type-mismatch`, `search-path-shadowing` and `unsupported-syntax` no longer apply to MySQL dialects; `docs/user/inspections.md` regenerated.
- MySQL and MariaDB (16g): the language layer resolves names by the server's rules (`NameRules`: tables and databases follow `lower_case_table_names`, columns and aliases never care case), `USE db` moves the default database for the statements after it, and `@x`/`@@x` are not names to resolve. `list_relations` reads one schema's tables and views in one query (`saveslot-mysql`), the third catalog read after `table_columns` and `estimate_rows`.
- MySQL and MariaDB (16f): `scripts/mysql-corpus.sh` fetches the MySQL 8.4.3 and MariaDB 11.8.1 test suites (GPL-2.0, never committed, into the git-ignored `target-corpus/`) and `crates/saveslot-sql/tests/mysql_corpus.rs` checks that our statement boundaries agree with the suites' own: 99.42% on MySQL and 99.54% on MariaDB, gate 97%. ADR-084 records the lexer and framing decisions, the pinned tags and the measured numbers; `docs/user/mysql-mariadb.md` explains version comments.
- MySQL and MariaDB (16f): the SQL parser understands their statements, so the editor no longer reports a syntax error for `LIMIT 5, 10`, `INSERT IGNORE`, `REPLACE`, `ON DUPLICATE KEY UPDATE`, `INSERT … SET`, multi-table `UPDATE` and `DELETE` (including `DELETE t1 FROM t1 JOIN …`), index hints (`USE INDEX (i)`), `STRAIGHT_JOIN`, `@variables` and `:=`, `->` and `->>`, `DIV`/`MOD`/`XOR`/`REGEXP`, `INTERVAL 1 DAY`, `MATCH … AGAINST`, `GROUP_CONCAT … SEPARATOR`, `CAST … AS SIGNED`/`CONVERT`, `SELECT … INTO @v`, `LOCK IN SHARE MODE`, table options and column attributes (`ENGINE=`, `AUTO_INCREMENT`, `UNSIGNED`, `ON UPDATE`, generated columns, `KEY`/`FULLTEXT`/`SPATIAL`), accounts such as `'user'@'host'`, and for MariaDB `CREATE SEQUENCE`, `RETURNING`, `FOR SYSTEM_TIME` and `WITH SYSTEM VERSIONING`. A `CREATE TRIGGER`, `FUNCTION` or `EVENT` that is missing a required part is reported. Bodies of routines are kept as written. A guard on a read-only connection refuses `REPLACE`, `INSERT IGNORE`, multi-table writes and `LOAD DATA`, and a multi-table `UPDATE` or `DELETE` without `WHERE` counts as unbounded. `REPLACE` is reported as an error on PostgreSQL and CockroachDB, which have no such statement.
- MySQL and MariaDB (16f): scripts are split into statements the way the server and the `mysql` client read them. `DELIMITER $$` … `DELIMITER ;` lines are client commands: they change where a statement ends and are never sent. A `CREATE PROCEDURE`, `FUNCTION`, `TRIGGER` or `EVENT` whose body is a `BEGIN … END` block (with `IF`, `CASE`, `WHILE`, `LOOP` and `REPEAT` blocks inside, nested) runs as one statement even under the default `;` delimiter, and so does MariaDB's `BEGIN NOT ATOMIC … END`. An unterminated block runs to the end of the text and reports a missing `END`. The editor, Run all, Run selection and the script runner (including a file read in chunks, which carries the delimiter from one chunk to the next) all use this framing. A test against the live servers checks that, under each combination of `ANSI_QUOTES` and `NO_BACKSLASH_ESCAPES`, a text we call one statement runs as one and a text we call two does not.
- MySQL and MariaDB (16f): the editor and the statement splitter read MySQL text as MySQL does: `#` and `-- ` comments (`--` needs a following space), `"…"` as a string unless the session uses `ANSI_QUOTES`, backslash escapes unless `NO_BACKSLASH_ESCAPES`, `/*!50000 … */` and `/*M!100100 … */` as code on a server new enough to run them (and a comment otherwise), `@x` and `@@sql_mode` as one name, `_utf8mb4'…'` and `X'…'` literals. A `;` inside any of these no longer ends a statement.
- MySQL and MariaDB (16e): the value editors for `ENUM` (a list read from the column type, including labels with quotes and commas), `SET` (one button per label, written in declared order) and `BIT(n)` (a whole number or `b'101'`, refused when it does not fit). Editing a `BLOB`, `BINARY` or `BIT` cell stores the bytes or number the grid showed, instead of the characters of the text. Opening a table on MySQL or MariaDB shows its estimated row count.
- ADR-083 gains "Editing decisions (16e)"; `docs/user/mysql-mariadb.md`, `editing-data.md` and `transactions.md` describe how MySQL and MariaDB edits are checked and applied, the statements that commit on their own, and the new value editors.
- Tests: conformance `edit_mysql` writes binary, bit, set, enum and geometry cells; `enum_labels` runs on MySQL and MariaDB; a UI test drives the enum, set and bit editors and applies their values.
- MySQL and MariaDB (16e): a statement that makes the server commit by itself (DDL, `LOCK TABLES`, `GRANT`, `ANALYZE TABLE`, `BEGIN`, `SET autocommit = 1`, …) asks first when a Manual or Smart console has work in an open transaction: "commits the open transaction", with Run and Cancel. It does not ask in auto-commit, on PostgreSQL, CockroachDB or SQLite, or for a statement that only reads. A dry run of such a statement is refused, because the server would apply it for real and the rollback would undo nothing.
- MySQL and MariaDB (16e): the console's Manual and Smart modes work on them. A chosen isolation level is set with `SET TRANSACTION ISOLATION LEVEL …` right before `START TRANSACTION` (it applies to that one transaction), and savepoints are named with backticks. `REPLACE` and `LOAD DATA` count as writes, so Smart mode starts a transaction for them.
- MySQL and MariaDB (16e): edits to a table can be applied. The whole change set runs in one transaction; the row you edited must still hold what the grid showed, compared byte for byte (a change of only case or a trailing space is a conflict, not applied over), and a conflict rolls everything back. A deadlock or lock-wait timeout is retried a few times; a connection lost at `COMMIT` is reported as "may or may not have been applied" and never retried. An insert shows the generated `AUTO_INCREMENT` id. Applying is refused while the session has a transaction of its own open, because `START TRANSACTION` would commit it. The planner asks the dialect for quoting, the null-safe comparison, `RETURNING` and the empty insert, so PostgreSQL, CockroachDB and SQLite output is unchanged.
- MySQL and MariaDB (16e): column values are categorised by type name (integers, decimals, floats, text, binary as `\x…`, dates and times, JSON), a `FLOAT` reads as the value the server compares, and `0000-00-00` dates stay as text. The panel aggregates know MySQL's average rule (the terms' scale plus four). New conformance tests read the extreme value of every column type on both servers, and the aggregates test runs on them.
- MySQL and MariaDB (16e): the page, keyset, filter, count, export and data-search planners quote through the dialect (backticks) instead of hard-coding PostgreSQL's double quotes; the dialect also gives the null-safe comparison (`<=>`), the byte-exact text of a column for optimistic checks, the `LIKE` escape clause and the text a page reads (binary and spatial values as `\x…`, `BIT` as a number, floats as the server prints them). `build_page_query` and `build_keyset_query` take the table's column types. `ServerInfo::dialect()` returns the dialect that follows the session's `sql_mode`. A table's columns for the grid are read on MySQL and MariaDB (`table_columns`). The paging, keyset, value-filter, data-search and foreign-key conformance tests now run on both servers.
- Admin integration tests that create, drop or list roles now run one at a time; listing roles while another test dropped one failed CI on CockroachDB.
- Test servers for MySQL (8.0, 8.4, 9) and MariaDB (10.11, 11.8), with TLS-only twins of 8.4 and 11.8, in `dev/docker-compose.yml`, the `db-up-mysql` and `test-mysql` recipes, and CI jobs (pull requests: MySQL 8.4 and MariaDB 11.8; nightly: every version). The tests read `SAVESLOT_TEST_MYSQL_URL`, `SAVESLOT_TEST_MYSQL_TLS_URL`, `SAVESLOT_TEST_MARIADB_URL` and `SAVESLOT_TEST_MARIADB_TLS_URL`. The CI job names `-p saveslot-mysql`, which Phase 16b creates.
- MySQL and MariaDB groundwork in `saveslot-core` (ADR-083): `mysql://` and `mariadb://` profile URLs, the two dialects (backtick quoting, literals that follow `NO_BACKSLASH_ESCAPES`), flavour detection from the server's version string, the `$n` to `?` rewrite their protocol needs, new capability flags, and `ServerInfo` fields for the SQL mode. No driver yet, so these engines cannot connect.
- New `saveslot-mysql` crate (ADR-082): connects to MySQL and MariaDB, runs statements, streams large results in bounded batches (a million rows stay under 50 MB), stops a running statement with `KILL QUERY`, and reads every value back as exact text (`BIT` as a decimal, binary as hex, zero dates and `838:59:59` kept). A read-only profile fails the connect if the server will not enforce it; the flavour comes from the server's version, not the URL scheme; updates report matched rows so an unchanged value is not mistaken for a conflict. Encrypted connections are refused for now rather than connected without encryption (16c). `mysql_async` 0.37.1 is pinned and `deny.toml` ignores RUSTSEC-2026-0620 (AVX-512 builds only) for its ed25519 login.
- MySQL and MariaDB profiles now connect through the same session handle as the other engines (`saveslot-pg` dispatches to `saveslot-mysql`): editor statements with bound values, bounded reads (the session reads `n+1` rows and kills the statement on the server instead of wrapping it in a derived table, which duplicate column names would break), streaming, statement timeout, read-only sessions and cancel. Cancel is `KILL QUERY` on a side connection and is sent only while the session is busy, so a late kill never stops the next statement. Applying edits, schema changes and bulk load answer with a typed "not available yet" error until 16e, 16h and 16i; the transaction state is followed from the statement text (`saveslot_core::transaction_after`) because the driver does not expose the server's flag.
- The conformance suite now runs on MySQL 8.x and MariaDB too (`SAVESLOT_TEST_MYSQL_URL`, `SAVESLOT_TEST_MARIADB_URL`): connection, execution, bound values, errors with their SQLSTATE and position, transactions, streaming, read-only refusal, cancel and column origins pass on both. Everything that needs introspection, edits, DDL, typed cells, load or maintenance skips itself through `targets_skipping`, printing the engine, the reason and the subphase that delivers it (16d, 16e, 16h, 16i; table maintenance had no owner and was added to the 16k checklist). Where the suite named a PostgreSQL SQLSTATE or `pg_sleep`, it now has each family's own.
- `~/.my.cnf` as a password source for MySQL and MariaDB profiles (`AuthSource::MyCnf`; the connection form offers it from Task 12): `saveslot-core::my_cnf` reads `[client]`, `[mysql]` and `[mariadb]` (later sections win), quoted values, `#` comments, `!include` and `!includedir` to five levels with cycles refused, and lists the option names it does not use, never their values. `saveslot-store` resolves the password only when the file's `user` and `host`, if it names them, are the profile's, and refuses a world-writable file as the `mysql` client does; a profile whose password is in the keychain never reads the file.
- MySQL and MariaDB connections in `saveslot-mysql`: TLS through the driver's rustls (`prefer` and `require` encrypt without verifying, `verify-full` checks the chain and the name against an explicit CA or the built-in roots, a client certificate is sent when both files are set, `verify-ca` is refused with a message naming `verify-full` because the driver cannot check the chain alone); the session reports the encryption the server negotiated; SOCKS5 and HTTP CONNECT proxies carry the session and its cancel connection; a host that is a socket path connects over the socket; a password is not sent over an unencrypted link to a `caching_sha2_password` server unless the profile option `mysql.allow_rsa_password_exchange` is `true`; a plugin the driver lacks is named in the error. Live tests cover the TLS servers, MariaDB `ed25519` and `mysql_native_password`, the SOCKS5 and HTTP proxies with cancel, and a socket file.
- The connection form can make a MySQL or MariaDB connection: a **MySQL** choice next to Server and SQLite file (the port follows the engine, a pasted `mysql://` or `mariadb://` URL fills the form), a **Socket file** field, `~/.my.cnf` in the password sources instead of `~/.pgpass`, TLS modes without `verify-ca`, and a Session tab with only the options that apply. *Test connection* lists the `~/.my.cnf` options SaveSlot does not use. What the form shows now comes from engine capabilities (`LOCAL_SOCKET`, `PGPASS_FILE`, `MY_CNF_FILE`, `PG_SESSION_SETTINGS`, `TLS_VERIFY_CA`), and `docs/user/connections.md` has a MySQL and MariaDB section.
- The object model knows what MySQL and MariaDB add (`saveslot-model`): an `Event` kind with its schedule, status and definer (listed in an *Events* group), table options (engine, row format, character set, collation, next auto-increment), invisible and unsigned columns, and each server's own databases (`mysql`, `sys`, `performance_schema`, `information_schema`) as system schemas through a new `Dialect::is_system_schema`, so a PostgreSQL schema named `sys` stays visible. `MODEL_VERSION` is 5: cached models of version 4 are discarded and read again, as ADR-019 says.
- MySQL and MariaDB tables, columns, indexes, keys and checks are read into the object model (`saveslot-mysql`): engine, row format, character set and the next auto-increment value, generated, invisible, unsigned and auto-increment columns, enum labels, defaults as SQL text, primary, unique and foreign keys, check constraints, and B-tree, hash, full-text, spatial, prefix-length and functional indexes. A server is one database node and each of its databases is a schema; the server's own databases (`mysql`, `sys`, `performance_schema`, `information_schema`) count as system schemas. MariaDB's `JSON` (stored as `LONGTEXT` with a check) is shown as `json` and its integer display widths (`int(11)`) are dropped. MySQL 8 caches the auto-increment counter for a day, so a read asks the server for current values.
- MySQL and MariaDB views, functions, procedures, triggers and events are read into the object model, with the full `CREATE` statement of each from `SHOW CREATE` once a schema is read at the sources level (and on demand for "View source"): a view's check option, a routine's arguments and return type, a trigger's table, timing and event, an event's schedule and status. Accounts and roles are listed as database-level objects when the session may read `mysql.user`; otherwise they are left out with a note in the log and everything else still loads.
- MySQL and MariaDB schemas get a change detector (`saveslot-mysql::fingerprint`): the server hashes the definitions of every table, column, index, key, check, view, routine, trigger and event of one database into a single value, so reopening a connection keeps the stored model when nothing changed and reads it again when anything did. Inserts, updates and the auto-increment counter do not move it (a schema is not re-read for data), and a column change moves it although InnoDB keeps no update time for the table. The conformance suite runs the random-DDL check on both flavours (no missed change in 200 operations) and tests every kind of change one by one.
- MySQL and MariaDB tables can be described (`saveslot-mysql::describe`, behind `SessionHandle::describe_table`): columns, keys, foreign keys (and those of tables in the same database that point at it), checks, indexes and the definition of a view, read for that one table only, so a click in a database of ten thousand tables does not read the other 9,999. Rows can be edited through the primary key, else through the narrowest unique key whose columns are all `NOT NULL`; generated columns are read-only and an auto-increment column takes a value or the next number.
- Reading a MariaDB database no longer slows down as the server grows: the keys of a table were read by joining two `information_schema` tables, and MariaDB opens every table of the schema again for each row of such a join. With ten thousand tables on the server one database of 250 took 6 seconds and the whole server 4 minutes; now the same server loads in about 11 seconds. The key columns, their kinds and the foreign key rules are read separately and put together in SaveSlot. The foreign keys that point at a table are looked up in the same database only, because the server-wide lookup costs 3 seconds on MariaDB at that size and grows with the server.
- The ten-thousand-table check (`tests/model_mysql_perf.rs`, run on demand because making the tables takes minutes): 40 databases of 250 tables and 21 columns, loaded at the structure level within the Phase 10 budget of 30 seconds on MySQL and MariaDB, and a second run that finds nothing changed reads only fingerprints.
- Internal: the transfer tests (`copy_matrix`, `export_formats`, `import_roundtrip`, `script_run`, `test_data`) skip MySQL and MariaDB with the reason "arrives in 16i" (they load rows and write PostgreSQL-typed fixtures); a MySQL role shows the shield icon, because the sidebar's pixel icon set has no "users" icon; the `model_core` snapshots gained the new column and table fields (`invisible`, `unsigned`, `auto_increment`, `mysql`) and nothing else; a read-only MySQL session is tested to read the model, describe a table and still refuse a write.
- Internal: the conformance suite gains `Target::create_private_database` and `drop_private_database` (MySQL's test user may not create databases, so the server's root account makes one and grants the test user that database only), and `model.rs`, `fingerprint.rs` and a new whole-server pipeline test run on MySQL and MariaDB. The skip notes of the other MySQL-skipping conformance files now name the phase that delivers what they wait for. The `model.rs` fixture declares its foreign key at table level, because MySQL parses and ignores a column-level `REFERENCES` (not yet run on PostgreSQL and CockroachDB).
- Internal: `ObjectKind::User` and `Role`; `event_schedule` in `saveslot-core::mysql_catalog`; the dev MySQL and MariaDB servers start with `--log-bin-trust-function-creators=1` so tests can create stored functions without SUPER; the conformance `Target::schema()` is the profile's database for MySQL and MariaDB; `object_source` and its conformance test now run on MySQL and MariaDB.
- Internal: `saveslot-core::mysql_catalog` holds the catalog rules that need no server (`CatalogShape`, `normalize_column_type`, `default_text`, `json_valid_column`, `strip_outer_parens`) and `enum_labels` parses `ENUM`/`SET` types; `saveslot-pg` gains `MySqlJob`/`on_mysql` (engine work on the MySQL actor's connection, like `on_sqlite`); `Column` gains `auto_increment`; `saveslot-mysql` now depends on `saveslot-model` (CLAUDE.md graph updated); the model tests run on MySQL 8.0, 8.4 and 9 and MariaDB 10.11 and 11.8.
- MySQL and MariaDB syntax errors now point at the place (`error_position` in `saveslot-core`): the server only reports `near '<rest of the statement>' at line N`, cut at 80 characters (MariaDB: 77 and `...`) and with a line number MariaDB gets wrong after a multi-line string, so the position is found from the fragment. Tests cover quoting under `ANSI_QUOTES` and `NO_BACKSLASH_ESCAPES`.
- Live tests check every recorded S23 text form against the running server (`tests/text_formats.rs`), so a server release that changes one fails a test.
- Spike S23 measured the text form of every MySQL and MariaDB type on five server versions (fixtures kept for the driver tests). Two rules came out of it: `FLOAT` columns are read as `DOUBLE` and written through `CAST(… AS FLOAT)`, because the server's own 6-digit text does not round-trip, and `BIT` is handled as an unsigned decimal.
- ADR-082 accepts `mysql_async` 0.37.1 as the MySQL and MariaDB driver (spike results in `spikes/mysql-driver/RESULTS.md`; `sqlx` was measured and rejected).
- v0.9 plan: Phase 16 (MySQL and MariaDB) is split into subphases 16a–16k and Phase 17 (workspaces and customization) into 17a–17l. Each parent phase doc gains a "Starting point" section and a subphase table.
- Phase 17a: ADR-085 (workspaces, proposed), spike S24 (`gix` can drive read-only Git; repositories must be opened with reduced trust, or status runs programs their config names), spike S25 not run (needs a download), and `CONTEXT.md` with the domain vocabulary.
- ADR-087 (MySQL and MariaDB administration); a new `ACCOUNTS_WITH_HOSTS` capability; conformance tests `admin_mysql`, `grants_mysql` and `maintenance` on every server version, and UI tests for grants, the account form and maintenance. A server error for a statement with a password no longer quotes the statement, and the engine capability test allows the server-read `LOCAL_INFILE` flag.
- ADR-086 (moving data in and out of MySQL and MariaDB). Test wrappers in `scripts/test-mysql-tools` run the client programs from the database images (`SAVESLOT_TEST_MYSQL_BIN`); dump and restore conformance and UI tests.
- ADR-075 records the MySQL and MariaDB plan formats and the check before measuring a write; plan fixtures from five server versions.

## [0.8.0] - 2026-12-18

Phase 15 ("Insight"): a smarter SQL editor, query plans, and administration views. Also new Pixel themes, and timings in the status bar.

### Added
- **SaveSlot Pixel themes** (Dark and Light): a retro look with square controls, pixel icons and a pixel font for labels. Turn on **Regular font for labels** in Settings → Appearance if it's hard to read. See `docs/user/settings.md`.
- **Operation timings:** the status bar shows how long your last action took (opening a table, sorting, applying, running a script…). Click it to see the last 200 actions split into steps, with the slowest step marked. Nothing is saved to disk.
- **Filter and ORDER BY bars** are now small SQL editors: colours, error underlines, hover help and completion. After `=`, `<>`, `<`, `>` or inside `IN (…)` they offer the column's allowed values (enums, `CHECK … IN (…)` lists).
- **Inspections:** the editor warns about likely mistakes (`UPDATE`/`DELETE` without `WHERE`, `= NULL`, mismatched types, unused CTEs, accidental cross joins, and more). Tune or hide them in `inspections.toml` or with `-- saveslot:ignore <id>`. See `docs/user/inspections.md`.
- **Quick fixes and refactorings (Alt+Enter):** fix a finding, rename an alias or `WITH` query, expand or collapse `*`, extract or inline a subquery, create a missing table or column.
- **Find usages and rename (Alt+F7):** on tables, views, sequences and columns; previews every change before rewriting scripts and running the database rename.
- **Explain and Explain Analyze (Ctrl+Alt+E, Ctrl+Alt+Shift+E):** a new **Plan** panel with a tree, row estimates vs actuals, timings, advice, a flame graph and compare with a previous run. Explain Analyze on writes is rolled back. Plans can be saved to a file.
- **PL/pgSQL and JSON checks:** function bodies and JSON/JSONPath strings are checked and coloured.
- **Live templates:** type `sel`, `ins`, `upd`, `cte`, … and press **Tab**; add your own in `templates/*.toml`. Postfix completion too (`.sel`, `.count`, `.isnull`).
- **Administration views** (PostgreSQL, CockroachDB): Activity, Locks, Server settings, Top statements and Roles, with filters, auto-refresh, and cancel/end session after a confirmation. See `docs/user/administration.md`.
- **Grants…** on tables, views and schemas: a roles × privileges matrix with the exact SQL shown first.
- **Role form** covers replication, row security, connection limit, expiry, memberships and a password (hashed on your machine, never shown or saved).
- **Maintenance…** on tables, views, schemas, indexes and the database: `VACUUM`, `ANALYZE`, `REINDEX`, `REFRESH MATERIALIZED VIEW`, `SPLIT AT` and more, as a cancellable background task.
- **CockroachDB backup, restore, export and import** from a dialog, with credentials masked everywhere.

### Changed
- SaveSlot Pixel is the new default theme. If you used the default Pastel theme, you are moved once and told how to switch back; other themes are kept.

### Fixed
- Large and small numbers show in full instead of exponent form (`4.455e+08` → `445500000`). Copy, edit and export are unchanged.
- You can type a space in the filter and ORDER BY bars again.
- The filter bars no longer re-suggest the word you just finished.
- Cancelling a maintenance task while it connects now stops it, and its history entry ends as `ok` or `error`.
- Administration tabs stop auto-refreshing while in the background.

### Internal
- Pixel themes: ADR-081, bundled Departure Mono and Pixelarticons, shared pixel builders, icon-coverage and contrast tests.
- Timings: ADR-079 and ADR-080, `saveslot-core::timing`, engine-neutral conformance tests.
- Language tooling in `saveslot-lang` (inspections, refactorings, usages, templates, PL/pgSQL, JSON); ADR-073 to ADR-075; spikes S21, S22, S30, S31.
- Plan model and parsers in `saveslot-core::plan`.
- Administration, grants, maintenance and CockroachDB jobs: ADR-076, ADR-077, new `Capabilities` flags, tests on PostgreSQL and CockroachDB.
- Filter bars use the code-editor engine.
- ADR-078 (dependency updates) and a weekly advisories workflow.
- Settings format version 2.
- `docs/user/inspections.md` uses LF line endings so its test passes on Windows CI; a flaky CockroachDB lock test fixed.
- Phase 15 plan rewritten as subphases 15a–15r; agent-skills docs under `docs/agents/`.
- Not done from phase 15: inline results (no editor API), template editor in settings, plan pan/zoom and DistSQL diagram, finished UI checks in a real window.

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

[0.10.0]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.10.0
[0.9.0]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.9.0
[0.8.0]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.8.0
[0.7.0]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.7.0
[0.6.0]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.6.0
[0.5.0]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.5.0
[0.4.0]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.4.0
[0.3.0]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.3.0
[0.2.0]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.2.0
[0.1.0-beta.1]: https://github.com/ProjectRojava/SaveSlot/releases/tag/v0.1.0-beta.1
