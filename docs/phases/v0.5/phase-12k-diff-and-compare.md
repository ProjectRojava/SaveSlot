# Phase 12k: Diff viewer and result compare (RUN-5)

| | |
|---|---|
| **Parent** | [Phase 12](phase-12-grid-pro.md) §12.11 |
| **Depends on** | Phase 11 (result tabs) |
| **Unblocks** | Phase 14 (text diff) |
| **Size** | M |

## Work

- [ ] Row diff in `saveslot-core`: match by chosen key columns or by position; added/removed/changed with cell-level changes.
- [ ] `DiffView` component: two panes, aligned rows, colouring, cell highlights, next/previous difference; generic over rows of cells so Phase 14 can diff text.
- [ ] Compare two result tabs; summary "12 changed, 3 added, 1 removed".

## Tests

- Unit/property: diff by key and by position.
- UI: compare two result tabs and navigate differences.
