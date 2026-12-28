# Phase 17f: DDL folder data sources

| | |
|---|---|
| **Milestone** | v0.10.0 (moved from v0.9, not started there) |
| **Parent** | [Phase 17](../v0.9/phase-17-workspace.md) §17.5 |
| **Depends on** | 17b; 17c (file watcher); Phase 14n (DDL to model), 14o (schema compare); 16h for MySQL dialect files |
| **Unblocks** | — |
| **Size** | M |

## Goal

A folder of `.sql` DDL files is a data source of its own: browsable in the explorer, used for completion and resolution, and comparable against a live database (SC-11).

## Work

- [x] **Data source kind "DDL folder"**: a folder and a dialect, defined in the workspace or globally. The model is built by `saveslot-schema::read_sql` (Phase 14n) from the files in name order, or the order the user sets.
- [x] **Explorer:** the DDL source browses like a live one, read-only; opening an object goes to its file and line.
- [x] **Language:** a file mapped to a DDL source completes and resolves against its model.
- [x] **Schema compare** (Phase 14o) between a DDL source and a live database, both directions; the generated migration opens in a console.
- [x] **Re-parse** on file change through the 17c watcher; parse errors listed in Problems with file and line.

## Tests

- Unit: model from a fixture folder; re-parse after an edit changes only what changed.
- Integration: compare a DDL folder with a live PostgreSQL, CockroachDB, SQLite and MySQL database (where 16h has landed) and apply the migration; compare again shows no difference.
- UI: explorer browsing, go to definition, Problems listing.

## Acceptance

Parent criterion 5: a DDL folder data source supports completion and compares against a live database.

## Docs

`docs/user/schema-tools.md` and `docs/user/workspaces.md`: DDL folders.

## Checked at the v0.10 freeze (2026-12-27)

Model, explorer, go to file, completion, Problems and following changes on disk: `saveslot-app/src/ddl_folder_ui_tests.rs`. Compare, migrate and compare again on PostgreSQL, CockroachDB, SQLite, MySQL and MariaDB: `a_saved_ddl_folder_migrates_a_database_and_then_they_are_equal`. Acceptance met.
