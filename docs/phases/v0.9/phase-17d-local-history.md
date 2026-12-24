# Phase 17d: Local history

| | |
|---|---|
| **Parent** | [Phase 17](phase-17-workspace.md) §17.4 |
| **Depends on** | 17b |
| **Unblocks** | — |
| **Size** | M |

## Goal

No edit to a script is ever lost: every file and console keeps a local history the user can browse, compare and restore, independent of Git (WS-4).

## Work

- [ ] **Snapshots** of files and consoles on save, on run, on external change, and every N minutes of editing (setting). Stored deduplicated by content hash in `saveslot.db`, with retention by age and total size (settings); never row data.
- [ ] **Labels:** user labels ("before refactor"); refactorings (15g, 15h through 17c) and Phase 14 migration scripts create a labelled snapshot of every file they change, before changing it.
- [ ] **Show history** for a file, folder or console: a list by time with labels, `DiffView` against the current text or between two snapshots, restore (itself a new snapshot, so it can be undone).
- [ ] **Deleted files** remain restorable from the folder's history.

## Tests

- Unit: deduplication, retention pruning, labelled snapshots kept past retention until the user deletes them.
- Integration: a rename through the refactoring creates labelled snapshots; restoring brings the file back byte for byte.
- UI: Show history, diff, restore.

## Acceptance

Parent criterion 3: local history restores a file to its state before a refactoring.

## Docs

`docs/user/workspaces.md`: local history.
