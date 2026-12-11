# Phase 13h: Run SQL file (RUN-7)

| | |
|---|---|
| **Parent** | [Phase 13](phase-13-data-movement.md) §13.7 |
| **Depends on** | Phase 9 (task system) |
| **Unblocks** | none |
| **Size** | M |

## Goal

Run a SQL file of any size against a connection with progress and flat memory.

## Work

- [ ] "Run SQL script…" on a connection: pick a file, stream it through the statement splitter in chunks (no full-file load), execute sequentially on a dedicated session.
- [ ] Progress by bytes; error policy (stop, or continue and log); optional single transaction; cancel with `cancel_until_idle`.
- [ ] Guard rails: refused on read-only profiles, confirmation on production.

## Tests

- Unit: chunked splitting gives the same statements as whole-text splitting, including statements, strings, comments and dollar quotes that cross chunk boundaries (property test).
- Integration on PG, CRDB and SQLite: stop and continue policies, single transaction rolls back on error.

## Acceptance

Criterion 5: a 2 GB SQL file shows progress and finishes with flat memory (benchmark, not in CI).
