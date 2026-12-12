# Phase 13g: Dump and restore (IO-7)

| | |
|---|---|
| **Parent** | [Phase 13](phase-13-data-movement.md) §13.6 |
| **Depends on** | Phase 9 (task system) |
| **Unblocks** | none |
| **Size** | L |

## Goal

Drive `pg_dump`, `pg_restore` and `psql` from a real UI with the connection's settings, and back up or restore SQLite files, without passwords ever appearing in process arguments.

## Work

- [x] Tool discovery: configured path → `PATH` → common install locations (Postgres.app, Homebrew, EDB installer, `/usr/lib/postgresql/*/bin`); `--version` detection; the newest tool compatible with the server major; a warning when the tool is older than the server.
- [x] `pg_dump` dialog: format (plain, custom, directory, tar), schema/table include and exclude, data-only / schema-only, `--no-owner`, `--no-privileges`, jobs (directory format), compression, extra arguments.
- [x] `pg_restore` / `psql -f` dialog: target database, clean / if-exists, single transaction, jobs, contents list (`pg_restore -l`) with item selection.
- [x] SQLite: backup to a file through the online backup API; restore by attaching and copying, with confirmation.
- [x] Execution in the driver runtime (`tokio::process`); password through `PGPASSWORD` or a temporary `0600` pgpass file deleted afterwards; SSH tunnel and TLS settings mapped to flags and environment (`PGSSLMODE`, `PGSSLROOTCERT`, …); live stderr log in the task; exit code mapped to success or failure. *Only the pgpass file is used (never `PGPASSWORD`); SaveSlot has proxies rather than SSH tunnels, and a proxied connection gets a local forwarder (ADR-051 §10–11).*
- [x] `docs/user/dump-restore.md`.

## Tests

- Unit: discovery order, version parsing and matching, argument building per option.
- Integration (PG client tools in CI): dump and restore round trip; selected-items restore.
- Criterion 7: no password in `/proc/<pid>/cmdline` (Linux).

## Notes

- CockroachDB has no `PG_CLIENT_TOOLS` capability (`pg_dump` cannot read its catalogs); its menu entries are hidden.
- Tests: `saveslot-core::pg_tools` units (order, versions, choice and warning, arguments, environment, pgpass escaping, TOC parsing and list file, archive detection); `saveslot-pg::tools` units with a fake tool; `saveslot-sqlite::backup` units (round trip, rollback, cancel, FTS); `saveslot-conformance/tests/dump_restore.rs` (custom dump of 300k rows by a dedicated role with `/proc/<pid>/cmdline` and `environ` checked while it runs, pgpass deleted afterwards, selected-items restore; SQLite through the session); `dump_ui_tests` (round trip with a live log, the older-tool warning and confirmation, SQLite backup and restore, read-only refusal). The integration workflow installs the PGDG client 18 and runs the conformance test with `SAVESLOT_TEST_PG_BIN`.

## Acceptance

Criteria 4 and 7.
