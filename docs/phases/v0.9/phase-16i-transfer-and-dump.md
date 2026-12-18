# Phase 16i: Import, export, copy, dump and restore

| | |
|---|---|
| **Parent** | [Phase 16](phase-16-mysql-mariadb.md) §16.5 |
| **Depends on** | 16e (apply and values) |
| **Unblocks** | — |
| **Size** | L |

## Goal

Data moves into, out of and between MySQL and MariaDB the way it does for the other engines: every file format, cross-source copy with type mapping, a fast load path when the server allows it, and dump and restore with the engines' own tools.

## Work

- [ ] **Type mapping** (`saveslot-core::type_map`): MySQL and MariaDB ↔ PostgreSQL, CockroachDB and SQLite pairs (today MySQL maps everything to `text`). Lossy pairs flagged in the copy preview (unsigned to signed, `SET`, zero dates, `YEAR`, spatial).
- [ ] **Load:** `LOAD DATA LOCAL INFILE` streamed from the pipeline when the server allows `local_infile` (capability, checked at connect); batched multi-row `INSERT` otherwise. The fallback is stated in the import dialog.
- [ ] **Export and streaming export** through the existing pipeline: bounded memory, cancel.
- [ ] **Cross-source copy** PG → MySQL and MySQL → SQLite, with the round-trip check; where `EXCEPT` is missing, the compare is client-side over sorted keys (pure, `saveslot-core`).
- [ ] **Dump and restore** with `mysqldump`/`mysql` and `mariadb-dump`/`mariadb`, as `pg_dump`/`psql` are run today (`saveslot-pg::tools`, ADR-051):
  - Discovery on `PATH` and configured folders, version check against the server.
  - The password through a temporary option file (`--defaults-extra-file`, `0600`, deleted when the process ends), never in arguments or the environment.
  - A proxied connection gets the same local forwarder as for `pg_dump`.
  - Options in the dialog: single transaction, routines, triggers, events, data only, structure only.

## Tests

- Unit: type-map pairs (snapshot), client-side compare.
- Integration: import every format into both engines with and without `local_infile`; PG → MySQL and MySQL → SQLite copies pass the round-trip check; dump and restore of a fixture schema on each engine; no password in process arguments (checked from `/proc` on Linux).

## Acceptance

Parent criterion 4: cross-source copy PG → MySQL and MySQL → SQLite pass the round-trip check (client-side where `EXCEPT` is unavailable).

## Docs

`docs/user/importing.md`, `docs/user/exporting.md`, `docs/user/copying.md` and `docs/user/dump-restore.md`: MySQL and MariaDB sections.
