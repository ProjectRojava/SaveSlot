# Phase 15d: Quick fixes and code actions

| | |
|---|---|
| **Parent** | [Phase 15](phase-15-insight.md) §15.3 |
| **Depends on** | 15b, 15c; 15a (S30: code actions menu) |
| **Unblocks** | — |
| **Size** | M |

## Goal

`Alt+Enter` on a finding, or anywhere a fix makes sense, offers the fix, and applying it is one undo step (ED-10).

## Work

- [ ] **Wiring:** the editor's `CodeActionProvider` returns the fixes for findings under the caret plus context actions; `Alt+Enter` opens the menu (`actions.rs`, `keymap.rs`, `CTX_SQL_EDITOR`). Applying a fix is one undo step.
- [ ] **Fixes**, each a pure function in `saveslot-lang` returning `TextEdit`s, with before/after fixtures:
  - Qualify a name (schema, or alias for an ambiguous column).
  - Add an alias to a relation, and use it in the statement.
  - Add a column to `GROUP BY`.
  - Add a `WHERE` stub (`WHERE /* condition */`, caret placed in it).
  - Add an explicit cast to the side that needs it.
  - Replace `= NULL` with `IS NULL`, `<> NULL` with `IS NOT NULL`.
  - Convert `NOT IN (subquery)` to `NOT EXISTS`.
  - Wrap the statement in `BEGIN … ROLLBACK`: offered only when the console has no open transaction and the engine has transactions.
  - Suppress the inspection for this statement, or for the file.
- [ ] **Create missing table or column:** on an unknown relation or column, opens the Phase 14 table dialog (create, or modify on the owning table) pre-filled with the name and, for a column, a type inferred from the comparison or the `INSERT` value. Nothing runs without the dialog's own preview and Execute.

## Tests

- Snapshot: before/after for every fix, per dialect where it differs; applying a fix leaves the text parsing without new errors.
- Unit: the inferred column type for the create fixes.
- UI: `Alt+Enter` lists the fixes of the finding under the caret; applying one is a single undo step; the create fix opens the table dialog with the name filled in.

## Acceptance

Every inspection with a named fix can be fixed with `Alt+Enter`, and the fixed text no longer triggers it.

## Docs

`docs/user/sql-editor.md`: quick fixes and `Alt+Enter`.
