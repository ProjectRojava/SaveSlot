# Phase 17: v0.9 part 2: workspace and customization

| | |
|---|---|
| **Milestone** | v0.9.0 (ships together with Phase 16) |
| **Depends on** | Phase 15 |
| **Unblocks** | Phase 18 |
| **Size** | L |
| **Roadmap refs** | [§7.13 WS](../../roadmap.md#713-workspace-files-and-history-ws), [§7.15 CU](../../roadmap.md#715-customization-and-extensibility-cu), [§8 Security](../../roadmap.md#8-security-privacy-and-safety) |
| **Feature IDs** | WS-1–WS-5; SC-11; CN-2, CN-15; NAV-1 (files, symbols), NAV-6; RUN-9; CU-2, CU-3, CU-5, CU-6; DBG-1 (stretch) |

> **Split across two releases.** 17a–17e shipped in v0.9.0. 17f–17l (DDL folder data sources, run configurations, imports from other tools, keymaps, themes, external tools and settings export, the debugger) were not started and moved to v0.10; their files are in [`docs/phases/v0.10/`](../v0.10/). Acceptance criteria 5, 6 and 7, and run configurations in criterion 1, are met there.

## Goal

SaveSlot becomes a place where SQL *projects* live: folders of scripts bound to data sources, committed to Git, with local history, bookmarks, run configurations, and DDL folders treated as data sources. Users can make SaveSlot feel like home with keymaps, themes, and external tools. If time allows, PostgreSQL routines get a debugger.

## Starting point

What v0.8 leaves that this phase builds on:

- There is no workspace yet. Consoles are drafts in `saveslot.db` (`saveslot-store::drafts`) and do not open or save `.sql` files.
- "Workspace" already names the main window in code (`saveslot-app::workspace`, key context `Workspace`), so ADR-085 has to settle the names.
- Settings layers exist (`saveslot-lang::layers`, ADR-073, CU-7): code style, inspection profiles, templates and extractors are read through ordered layers, tested with two; v0.8 has only the user's config folder.
- 15h built the pure parts of find usages and rename (`saveslot-lang::usages`, all-or-none folder rewrite in `saveslot-store::script_files`), with search in the current script only. The Find panel, the rename preview tree and searching other consoles, drafts and model sources are still open.
- DDL files to model (`saveslot-schema::read_sql`, 14n) and schema compare (14o) exist.
- Search Everywhere (`palette.rs`) has All, Objects, Actions, Settings and Sources tabs.
- Key bindings come from one table in `keymap.rs` with a conflict test and `[keybindings]` overrides in `settings.toml`; there are no presets.
- Themes (`saveslot-app::theme`, 15s): pastel, pixel and classic built-ins, user theme files with a catalogue reload, and follow-OS appearance at start-up. There is no high-contrast theme or per-token editor colours.
- SSH tunnels do not exist, so importing SSH settings from other tools can only report them.
- Neither `notify` nor `gix` is a dependency yet.

## In scope

- Workspaces (`.saveslot/`), Files tool window, scratches, file ↔ data source mapping, workspace-scoped data sources and settings
- File index → Search Everywhere files/symbols, find usages across the workspace
- Local history; Git status (read-only)
- Bookmarks; run configurations
- DDL data sources (folders of `.sql` files)
- Import data sources from DBeaver and DataGrip config files
- Keymaps, themes, external tools, settings export/import
- PL/pgSQL debugger (stretch)

## Out of scope

- Git operations (commit, branch, merge, push): roadmap §3.2
- Integrated terminal (WS-8, after v0.10)
- WASM plugins (CU-8, after v0.10)
- AI assistant (AI-1–AI-6): parked, not scheduled; the plan is kept in [Parked: AI assistant](../later/ai-assistant.md)

## Work breakdown

### 17.1 Decisions and spikes

- [ ] **ADR: workspace format.** `.saveslot/workspace.toml` (version, data sources, mappings, layout reference), `.saveslot/virtual.toml` (Phase 14), `.saveslot/run.toml`, `.saveslot/code-style.toml`, `.saveslot/inspections.toml`, `.saveslot/templates/`, `.saveslot/extractors/`; `.saveslot/local/` for per-user, never-committed state (with an auto-generated `.gitignore`). Secret-detection check on every write (roadmap §8).
- [ ] **Spike S24: `gix`.** Read-only status (index vs worktree vs HEAD), blob at HEAD for diffs, ignore rules; performance on a 10k-file repository; no shelling out to `git`.
- [ ] **Spike S25 (stretch): `pldbgapi`.** Drive a PL/pgSQL debug session through the extension's functions (target session + proxy session), breakpoints, stepping, variables, stack. Decide go/no-go for DBG-1 in v0.9.

### 17.2 Workspaces and files (WS-1–WS-3, CN-2)

- [ ] Open folder → workspace; recent workspaces on the start screen; "no workspace" mode keeps working as before (user-level everything).
- [ ] Files tool window: tree with create/rename/move/delete (to OS trash), drag and drop, reveal in OS, attach external folders.
- [ ] File ↔ data source/database/schema mapping (per file or per folder, inherited), shown in the editor toolbar; changing it rebinds the analysis context.
- [ ] Workspace data sources: defined in `workspace.toml` (no secrets; secrets keyed by workspace+data source id in the keychain), merged with global data sources in the explorer with a scope badge.
- [ ] Scratch files: any language, stored in the config dir, listed in Files under "Scratches".
- [ ] Workspace scope for code style, inspection profiles, templates, extractors becomes active (resolution code from Phase 15).

### 17.3 Index, search, navigation (NAV-1, NAV-6, NAV-3 completion)

- [ ] Workspace file index: file paths + parsed symbols (statements, CTE names, created objects) updated by a file watcher (`notify`) off the UI thread.
- [ ] Search Everywhere gains Files and Symbols tabs; Go to File (`Ctrl+Shift+N`) and Go to Symbol.
- [ ] Find usages and object rename (Phase 15) now cover all workspace files through the index.
- [ ] Bookmarks: line bookmarks in files, object bookmarks in the explorer, mnemonic bookmarks (0–9, A–Z), Bookmarks tool window.

### 17.4 Local history and Git (WS-4, WS-5)

- [ ] Local history: snapshot files and consoles on save, on run, on external change, and every N minutes of editing; stored deduplicated (content hash) in `saveslot.db` with retention (days/size); "Show history" for a file, folder, or console with `DiffView`, restore, and labels ("before refactor").
- [ ] Refactorings and Phase 14 migration scripts create a labeled snapshot automatically.
- [ ] Git (read-only via `gix`): file status colors in Files, gutter change markers (added/modified/deleted vs HEAD), "Diff with HEAD" in `DiffView`, branch name in the status bar.

### 17.5 DDL data sources (SC-11)

- [ ] A data source of kind "DDL folder": files parsed into a model (Phase 14 DDL-to-model builder) with dialect chosen per data source; browsable in the explorer; completion and resolution against it; schema compare against live databases (Phase 14).
- [ ] Re-parse on file change; parse errors listed in Problems.

### 17.6 Run configurations (RUN-9)

- [ ] Named configurations: file or console + data source + schema + parameter values + transaction mode; run/debug from the toolbar dropdown and Search Everywhere; stored in `.saveslot/run.toml`.

### 17.7 Imports from other tools (CN-15)

- [ ] DBeaver `data-sources.json` and DataGrip `dataSources.xml`/`dataSources.local.xml`: import hosts, ports, databases, users, SSH settings, TLS settings, folders, colors where mappable; never passwords; mapping report listing anything skipped.

### 17.8 Customization (CU-2, CU-3, CU-5, CU-6)

- [ ] Keymaps: SaveSlot default, IntelliJ/DataGrip-style, VS Code-style presets as TOML; user overrides in `keymap.toml`; Keymap settings page with search by action or by shortcut (press keys to search), conflict detection and resolution; action names frozen as stable API (alias table for renames).
- [ ] Themes: built-in light, dark, high-contrast; user themes from GPUI Kit theme JSON in the themes folder with live reload; follow OS appearance (if Phase 0 found it available; otherwise documented limitation); separate editor color scheme overrides for SQL token kinds.
- [ ] External tools: name, program, args with placeholders (`$FILE`, `$FILE_DIR`, `$SELECTION`, `$DATASOURCE_HOST`, `$DATASOURCE_PORT`, `$DATASOURCE_DB`, `$DATASOURCE_USER`; never the password), working dir, output to Output tool window or a new file; runnable from Find Action.
- [ ] Settings export/import: single TOML archive of settings, keymap, code style, templates, extractors, themes, and global data sources without secrets; import shows a diff and lets the user choose sections.

### 17.9 PL/pgSQL debugger (DBG-1, stretch)

- [ ] Only if S25 is go. Detect `pldbgapi`; explain installation if missing. Breakpoints in the routine editor gutter, start a debug run with parameters, step over/into/out, continue, variables panel (with edits where supported), call stack, stop. Debug sessions use dedicated connections and are cleaned up on stop or disconnect.
- [ ] If no-go or not finished at feature freeze: moves to a later milestone without blocking v0.10 (roadmap §3.2, V6).

## Acceptance criteria

1. A workspace committed to Git (with `.saveslot/`) opens on a second machine with data sources, mappings, run configurations, code style, and virtual FKs intact; only passwords are requested; the secret check blocks writing a password into `.saveslot/`.
2. Renaming a table updates references in all workspace files (not just open ones).
3. Local history restores a file to its state before a refactoring.
4. Git gutter markers match `git diff` on a modified file.
5. A DDL folder data source supports completion and compares against a live database.
6. The DataGrip-style keymap maps every SaveSlot action that has a DataGrip equivalent; conflicts are detected.
7. Importing a DBeaver and a DataGrip config creates data sources with SSH/TLS settings and no passwords.

## Testing

- Unit/property: workspace TOML round trip and migrations, secret detection, index updates under file churn, keymap conflict detection.
- Integration: `gix` status on fixture repos, importer fixtures from both tools.
- UI: Files operations, local history restore, run configurations, settings import diff.

## Risks

- **File watching across platforms** (inotify limits, network drives): polling fallback with a warning.
- **Scope:** this is a large phase; DBG-1 is already slippable; if needed, external tools and settings export can move to a later milestone without affecting stability promises.

## Subphases

This phase is too large for one change. It is implemented as the subphases below; each has its own checklist, tests and acceptance. The criteria above are met when all of them are done (criterion 7 is adjusted in 17h: SSH settings are reported, not imported, until SSH tunnels exist).

| Subphase | Scope | Depends on | Size | Release |
|---|---|---|---|---|
| [17a](phase-17a-spikes-and-adrs.md) | ADR-085 (workspaces, naming, format, secrets, scopes); spikes S24 (`gix`), S25 (`pldbgapi`) | Phase 15 | M | v0.9 |
| [17b](phase-17b-workspaces-and-files.md) | Open folder, Files window, editing files, mappings, workspace data sources, secret check, scratches, workspace scope (WS-1–WS-3, CN-2) | 17a | L | v0.9 |
| [17c](phase-17c-index-search-bookmarks.md) | File index and watcher, Files and Symbols in Search Everywhere, workspace-wide usages and rename, bookmarks (NAV-1, NAV-6, NAV-3) | 17b | L | v0.9 |
| [17d](phase-17d-local-history.md) | Local history with labels, diff and restore (WS-4) | 17b | M | v0.9 |
| [17e](phase-17e-git-status.md) | Read-only Git: status, gutter markers, diff with HEAD, branch (WS-5) | 17a, 17b | M | v0.9 |
| [17f](../v0.10/phase-17f-ddl-data-sources.md) | DDL folder data sources (SC-11) | 17b, 17c | M | v0.10 |
| [17g](../v0.10/phase-17g-run-configurations.md) | Run configurations (RUN-9) | 17b | M | v0.10 |
| [17h](../v0.10/phase-17h-import-from-other-tools.md) | Import from DBeaver and DataGrip (CN-15) | — | M | v0.10 |
| [17i](../v0.10/phase-17i-keymaps.md) | Keymap presets, `keymap.toml`, settings page, stable action names (CU-2) | — | M | v0.10 |
| [17j](../v0.10/phase-17j-themes.md) | High-contrast themes, live reload, OS appearance while running, token colours (CU-3) | 15s | S | v0.10 |
| [17k](../v0.10/phase-17k-external-tools-and-settings-export.md) | External tools, settings export and import (CU-5, CU-6); may slip | — | M | v0.10 |
| [17l](../v0.10/phase-17l-plpgsql-debugger.md) | PL/pgSQL debugger (DBG-1, stretch) | 17a (S25 go) | L | v0.10 |

Suggested order:

- **Workspace track:** 17a → 17b → 17c → 17f; 17d, 17e and 17g any time after 17b.
- **Customization track:** 17h, 17i and 17j any time; 17k last, as the parent's risks allow it to slip.
- **Debugger:** 17l only after S25 is go, and only with time to spare before feature freeze.

## Definition of done

Acceptance criteria green together with Phase 16 for 17a–17e in v0.9.0, and together with Phase 18 for 17f–17l in v0.10.0; `docs/user/workspaces.md` and `docs/user/customization.md` written.
