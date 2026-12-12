# Phase 14g: Table dialog

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.6 |
| **Depends on** | 14b, 14e, 14f |
| **Unblocks** | 14k |
| **Size** | L |

## Goal

Create and change tables through a form that shows exactly the SQL it will run (SC-1, SC-4). This also sets up the dialog pattern that 14k reuses.

## Work

- [ ] **Pattern.** The dialog edits a copy of the model object. `diff(original, edited)` produces the changes, the DDL preview updates as you type, and **Execute** runs those statements through the runner (14b); the model then refreshes. **Copy SQL** and **Open in console** are offered instead of running.
- [ ] **Stale originals.** Before running, the table is read again. If it changed on the server since the dialog opened, the dialog shows what changed and regenerates the SQL. It never runs changes computed against an old copy.
- [ ] **Tabs:**
  - Columns: name, type with completion, nullable, default, identity or generated, collation, comment. Reordering columns applies only to new tables, or through a rebuild where the engine needs one (SQLite).
  - Keys.
  - Foreign keys: target table and column pickers, on delete and on update.
  - Checks: expression editor with completion.
  - Indexes.
  - Comment.
  - Partitioning and Options (storage parameters, tablespace, unlogged, row-level security) come in 14k, once 14h and 14i cover them.
- [ ] **Preview.** Destructive changes are marked with their explanation, and SQLite rebuild steps are labelled.
- [ ] **Entry points:** **New table…** and **Modify table…** in the explorer, and from a table's Structure tab.

## Tests

- UI (fake session): the preview text equals the executed text; a table changed on the server is detected before running.
- Integration on each engine: an error rolls the transaction back; the SQLite rebuild path is shown and runs.

## Acceptance

Adding a column, a foreign key and a partial index through the table dialog shows the exact SQL that then runs, and the model refreshes.

## Docs

`docs/user/schema-tools.md`: creating and changing tables.
