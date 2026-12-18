# Phase 17c: File index, search, usages and bookmarks

| | |
|---|---|
| **Parent** | [Phase 17](phase-17-workspace.md) §17.3 |
| **Depends on** | 17b; Phase 15h (usages and rename) |
| **Unblocks** | — |
| **Size** | L |

## Goal

Everything in the workspace is findable: files and symbols from Search Everywhere, find usages and object rename across every workspace file (not just open ones), and bookmarks to come back to (NAV-1, NAV-6, NAV-3 completion).

## Work

- [ ] **Workspace file index** off the UI thread: paths plus parsed symbols per file (statements, CTE names, created and referenced objects) from `saveslot-lang`, under the file's mapped dialect. Updated by a `notify` file watcher; a polling fallback with a warning where watching fails (inotify limits, network drives). Persisted in `.saveslot/local/` or `saveslot.db` per ADR-084, so reopening a workspace is fast.
- [ ] **Search Everywhere** (`palette.rs`) gains Files and Symbols tabs next to All, Objects, Actions, Settings and Sources; Go to File (`Ctrl+Shift+N`) and Go to Symbol.
- [ ] **Find usages and rename through the index.** The 15h search scope (open consoles, drafts, model sources, a chosen folder) uses the workspace index instead of the folder. Finishes what 15h left open and this needs: the Find panel, the rename dialog's preview tree with checkboxes, searching consoles, drafts and model sources from the UI with progress.
- [ ] **Bookmarks:** line bookmarks in files and consoles, object bookmarks in the explorer, mnemonic bookmarks (0–9, A–Z); a Bookmarks tool window. Line bookmarks follow edits; stored in `.saveslot/local/` (per user) inside a workspace, in the config folder outside one.

## Tests

- Property: index updates under file churn (create, edit, rename, delete in random order) match a full rebuild.
- Unit: symbol extraction per dialect; bookmark positions after edits.
- Integration: rename of a table rewrites references in a 500-file workspace including closed files; all or none when a write fails.
- UI: Files and Symbols tabs, Go to File, the rename preview, Bookmarks window.

## Acceptance

Parent criterion 2: renaming a table updates references in all workspace files, not just open ones.

## Docs

`docs/user/search-and-navigation.md`: files, symbols, bookmarks, workspace-wide usages.
