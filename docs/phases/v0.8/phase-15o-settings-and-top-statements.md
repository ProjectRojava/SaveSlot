# Phase 15o: Server settings and top statements

| | |
|---|---|
| **Parent** | [Phase 15](phase-15-insight.md) §15.9 |
| **Depends on** | 15n (ADR, capabilities), 15k (explain) |
| **Unblocks** | — |
| **Size** | M |

## Goal

See how the server is configured and which statements cost the most, and go from an expensive statement to its plan in one click (AD-5, AD-6).

## Work

- [ ] **Settings** (AD-5), read-only:
  - PostgreSQL `pg_settings`: name, value, unit, source, category, description, pending restart; CockroachDB cluster settings: name, value, type, description, whether it differs from the default.
  - Filters: "changed from default", by category, by name.
  - **Copy `SET`/`ALTER SYSTEM`/`SET CLUSTER SETTING`** puts a statement in a new console to edit and run there; nothing is changed from the view.
- [ ] **Top statements** (AD-6):
  - PostgreSQL `pg_stat_statements` when the extension is installed and loaded. Otherwise the view explains how to enable it (`shared_preload_libraries`, `CREATE EXTENSION`); SaveSlot never creates the extension or changes configuration.
  - CockroachDB statement statistics (the source S31 chose).
  - Columns: query (normalised), calls, total and mean time, rows, and the engine's extras (shared buffers hit and read, retries).
  - Sort by total or mean time, calls or rows; filter by text, user or database.
  - **Open in console** and **Explain**: the normalised query (with `$n` placeholders) opens in a console. Explain uses a generic plan where the server has one (S22); otherwise it opens the parameter prompt. It never runs `EXPLAIN ANALYZE` on its own.
  - **Reset statistics** is not offered (it changes server state for everyone).

## Tests

- Integration on PostgreSQL (with and without `pg_stat_statements`) and CockroachDB: settings list with the changed-from-default filter; top statements list a statement this test ran.
- UI: the "how to enable" message when the extension is missing; Explain opens the plan tab with a generic plan or the parameter prompt.

## Acceptance

The settings view lists changed settings on PostgreSQL and CockroachDB; a statement run by the test appears in top statements and opens explained in a console.

## Docs

`docs/user/administration.md`: server settings and top statements.

## Status

Done: Settings and Top statements tabs with integration tests on both engines (PostgreSQL without the extension). Not done: name/category/text filter inputs, a UI test for the generic-plan Explain; Explain opens the statement in a console rather than the plan tab.
