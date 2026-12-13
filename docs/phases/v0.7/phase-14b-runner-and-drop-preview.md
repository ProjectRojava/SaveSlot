# Phase 14b: Schema change runner and drop preview

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.2 |
| **Depends on** | 14a (ADR-059, S26) |
| **Unblocks** | 14e (statement type), 14g, 14j (runner) |
| **Size** | M |

## Goal

One safe way to run schema changes, which every later dialog and editor uses (SC-4). Its first user is dropping an object with a preview of everything that depends on it (SC-3). This is the first schema feature users see, and it needs no diff engine.

## Work

- [ ] **Statements.** The statement type from ADR-059: SQL, the object, where it runs (inside the transaction, before `BEGIN`, after `COMMIT`, or on its own), and whether it is destructive and why.
- [ ] **Runner.**
  - It runs exactly the statements the preview showed; nothing is generated again between preview and run.
  - Everything placed inside the transaction runs in one transaction. Statements placed before or after it run just before `BEGIN` or just after `COMMIT` (SQLite's `PRAGMA foreign_keys` around a rebuild, 14f), so the rebuild itself is still one transaction.
  - Only two things give up the single transaction: an engine without transactional DDL, or a statement that must run on its own (`CREATE INDEX CONCURRENTLY`, and whatever else S26 found). The runner then says so before running, runs the statements one by one, stops at the first error and reports which ones ran.
- [ ] **Safety** (CLAUDE.md §5):
  - Read-only profiles refuse before `BEGIN`.
  - Production profiles ask for confirmation.
  - Guard rails (Phase 11f) classify every statement.
  - Pending data edits on an affected table block the run, with the usual prompt.
  - History records the statements.
  - Cancel uses `cancel_until_idle`.
- [ ] **Errors.**
  - Any error rolls back.
  - A lost connection at `COMMIT`, or a schema-change failure reported after `COMMIT` (CockroachDB, S26), is treated as an ambiguous commit: never retried, the schema is read again, and the user is told what may have been applied.
  - `40001` retries the whole transaction under the existing bounded policy.
- [ ] **Refresh.** After a run, the affected schemas are introspected again (`saveslot-lang::guard::ddl_schemas` names them).
- [ ] **Capabilities.** Add the flags ADR-059 lists; the UI branches on them, never on the engine.
- [ ] **Drop with dependency preview.**
  - **Drop…** on any object in the explorer first loads the schema's dependencies if they are not loaded yet.
  - It lists the dependents recursively from the model (`dependency_rows`) and what `CASCADE` would also remove.
  - The user chooses `RESTRICT` or `CASCADE` where the engine has `DROP … CASCADE`. On SQLite, which has none, it lists the views that would break and the triggers that go with the table.
  - The exact SQL is shown, then run through the runner.

## Tests

- Unit: recursive dependents, including cycles; the drop statement for each kind and option.
- UI (fake session): the executed text equals the preview; read-only refuses before `BEGIN`; a production profile asks first; pending edits block.
- Integration on PostgreSQL, CockroachDB and SQLite:
  - `RESTRICT` on an object with dependents fails and leaves everything in place.
  - `CASCADE` removes exactly the listed dependents.
  - A failing statement rolls the transaction back.

## Acceptance

Dropping a table with three dependent views lists all three before running.

## Docs

`docs/user/schema-tools.md`: dropping objects, and how SaveSlot runs schema changes (transactions, confirmation, what happens when a change fails).

## Implementation notes

- The schemas read again after a drop are those of the listed dependents, not from `guard::ddl_schemas`.
- A drop is one statement, so the warning shown before running statements one by one has no screen yet. The runner
  supports it and 14g is its first user.
- UI tests run on SQLite. PostgreSQL and CockroachDB are covered by `saveslot-conformance/tests/drop.rs`.
- The dialog has not been looked at in a real window.
