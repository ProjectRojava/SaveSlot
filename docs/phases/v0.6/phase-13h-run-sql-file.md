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

- [x] "Run SQL script…" on a connection: pick a file, stream it through the statement splitter in chunks (no full-file load), execute sequentially on a dedicated session.
- [x] Progress by bytes; error policy (stop, or continue and log); optional single transaction; cancel with `cancel_until_idle`. *Continue inside a single transaction uses a savepoint per statement; scripts run without the profile's statement timeout (ADR-052).*
- [x] Guard rails: refused on read-only profiles, confirmation on production.

## Tests

- Unit: chunked splitting gives the same statements as whole-text splitting, including statements, strings, comments and dollar quotes that cross chunk boundaries (property test).
- Integration on PG, CRDB and SQLite: stop and continue policies, single transaction rolls back on error.

## Notes

- The menu entry is on a database in the schema tree (**Run SQL script…**), like Dump and Restore.
- psql meta commands are skipped and logged; `COPY … FROM stdin` fails with a pointer to Restore (ADR-052 §6).
- CockroachDB 25.1+ commits an open transaction before DDL (`autocommit_before_ddl`). Single-transaction scripts turn it off on their session. The same fault was found and fixed in the load path used by import and copy, where a failed load kept its `CREATE TABLE` and a Replace its `DROP TABLE` (ADR-052 §5).
- Tests: `saveslot-core::script` units and a proptest (chunked = whole-text splitting, every chunk size; BOM; invalid UTF-8 offset); `saveslot-transfer/tests/script_run.rs` (stop, continue, single transaction with both policies, clean commit, read-only refusal) on PG, CRDB and SQLite; `saveslot-conformance/tests/load.rs` `a_rolled_back_load_undoes_its_create_and_drop`; `script_ui_tests` (background task with byte progress and the log, single-transaction rollback, read-only refusal) on all three engines.
- User doc: `docs/user/run-sql-file.md`.

## Acceptance

Criterion 5: a 2 GB SQL file shows progress and finishes with flat memory (benchmark, not in CI). *Measured with `saveslot-transfer/tests/script_perf.rs` (Linux on WSL2, release, SQLite on disk): 2,048 MB, 36,133 statements in 27.2 s (75 MB/s), RSS +28 MB, progress throughout (ADR-052).*
