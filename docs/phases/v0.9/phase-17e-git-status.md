# Phase 17e: Git status (read-only)

| | |
|---|---|
| **Parent** | [Phase 17](phase-17-workspace.md) §17.4 |
| **Depends on** | 17a (S24), 17b |
| **Unblocks** | — |
| **Size** | M |

## Goal

A workspace in a Git repository shows what changed: file status colours, gutter markers against HEAD, a diff with HEAD and the branch name. SaveSlot never writes to the repository (WS-5); Git operations stay out of scope.

## Work

- [ ] **Status** through `gix` (S24), off the UI thread, refreshed by the 17c file watcher: added, modified, deleted, untracked and ignored, as colours in Files.
- [ ] **Gutter markers** in the editor for added, modified and deleted lines against the blob at HEAD, recomputed as the user types (line diff from `saveslot-core::text_diff`).
- [ ] **Diff with HEAD** in `DiffView`.
- [ ] **Branch name** in the status bar; detached HEAD shown as a short id.
- [ ] Repositories SaveSlot cannot read (unsupported extensions, a broken index) show a one-line notice and no markers, never an error dialog.

## Tests

- Integration: `gix` status on fixture repositories (fresh, modified, staged, untracked, ignored, detached, submodule present).
- Unit: gutter markers match `git diff --unified=0` on generated edits (fixtures produced once by `git` and committed).
- UI: markers update on typing; Diff with HEAD opens.

## Acceptance

Parent criterion 4: Git gutter markers match `git diff` on a modified file.

## Docs

`docs/user/workspaces.md`: Git status and its limits.
