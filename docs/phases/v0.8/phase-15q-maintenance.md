# Phase 15q: Maintenance actions

| | |
|---|---|
| **Parent** | [Phase 15](phase-15-insight.md) §15.9 |
| **Depends on** | 15n (ADR, capabilities); Phase 14 (runner); Phase 13 (background tasks) |
| **Unblocks** | — |
| **Size** | M |

## Goal

Run routine maintenance from the explorer with the options in a form and the exact SQL shown, without blocking the rest of the app (AD-7).

## Work

- [ ] **Actions**, offered on the objects they apply to and only where the capability is set:
  - PostgreSQL: `VACUUM` (`FULL`, `FREEZE`, `ANALYZE`, `VERBOSE`, `INDEX_CLEANUP`, `PARALLEL` where the version has them), `ANALYZE`, `REINDEX` (`CONCURRENTLY` from the version that has it) on an index, table, schema or database, `REFRESH MATERIALIZED VIEW [CONCURRENTLY]` (concurrently only with a unique index, explained otherwise).
  - SQLite: `VACUUM`, `ANALYZE`, `REINDEX`.
  - CockroachDB: `ALTER TABLE/INDEX … SPLIT AT` (values entered and typed by the column types), `SCATTER`, and `ANALYZE` (statistics).
- [ ] **Dialogs:** options, a live SQL preview, Copy SQL and Open in console. Statements that cannot run in a transaction (`VACUUM`, `REINDEX … CONCURRENTLY`, `REFRESH … CONCURRENTLY` where it applies) are placed to run on their own (ADR-059), and the dialog says so.
- [ ] **Running:** through the runner (read-only profiles refuse, production profiles confirm, guard rails classify, history records), as a background task in the task manager with elapsed time and Cancel (`cancel_until_idle`). `VERBOSE` output and notices go to the task's output.
- [ ] A warning before `VACUUM FULL` and non-concurrent `REINDEX`: they lock the table.

## Tests

- Snapshot: generated statements for each action and option per dialect and version.
- Integration on PostgreSQL, CockroachDB and SQLite: each action runs on a `phase15_` table and the table is intact afterwards; `VACUUM` outside a transaction works through the runner; cancel stops a long `VACUUM FULL`.
- UI: previewed text equals executed text; read-only profiles refuse; production profiles confirm; the task appears in Background Tasks.

## Acceptance

Every action runs from its dialog on the engines that have it, as a background task, with exactly the previewed SQL.

## Docs

`docs/user/administration.md`: maintenance actions and what each one locks.

## Status

Done: pure statement builders per engine and version, the Maintenance dialog with live preview, lock warnings, Copy SQL, Open in console, a cancellable background task, guards, and integration tests on all three engines. Not done: a cancel test on a long VACUUM FULL; actions from schema, database and index nodes; the history entry is not updated when the task ends.
