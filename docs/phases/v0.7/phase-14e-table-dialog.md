# Phase 14e: Table dialog

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.3 |
| **Depends on** | 14c, 14d |
| **Unblocks** | 14h |
| **Size** | L |

## Goal

Create and modify tables through a form that shows exactly the SQL it will run (SC-1, SC-4). This also establishes the dialog pattern 14h reuses.

## Work

- [ ] Pattern: dialog edits a *copy* of the model object → `diff(original, edited)` → DDL preview pane updates live → "Execute" runs in a transaction (where `TRANSACTIONAL_DDL`) or warns and runs statement-by-statement → model refresh.
- [ ] Table dialog tabs: Columns (grid with name, type with completion, nullable, default, identity/generated, collation, comment; reorder affects only new tables unless "rebuild" chosen), Keys, Foreign keys (target table/columns pickers, on delete/update), Checks (expression editor with completion), Indexes, Partitioning (PG declarative: method, key, partitions with bounds), Options (unlogged, storage params, tablespace, RLS on/force), Comment.
- [ ] Every dialog has "Copy SQL" and "Open in console" instead of executing.

## Tests

- UI: preview text equals executed text (fake session).
- Integration: execute in a transaction and roll back on error; the non-transactional path warns.

## Acceptance

Adding a column, an FK and a partial index through the table dialog shows the exact SQL that then runs, and the model refreshes.
