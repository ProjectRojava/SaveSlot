# Phase 16h: DDL generator and schema diff

| | |
|---|---|
| **Parent** | [Phase 16](phase-16-mysql-mariadb.md) §16.5 |
| **Depends on** | 16d (model), 16f (DDL grammar for DDL-to-model) |
| **Unblocks** | Phase 17 (DDL folder data sources in a MySQL dialect) |
| **Size** | L |

## Goal

The Phase 14 schema tools (table and object dialogs, generated SQL, schema compare, migration scripts, DDL files to model) produce correct MySQL and MariaDB DDL, with the server's online-DDL options in reach.

## Work

- [ ] **DDL generator** (`saveslot-schema::ddl`) for tables, columns, indexes, foreign keys, checks, views, routines, triggers and events, as a MySQL base with MariaDB differences by flag (ADR-083). `CREATE TABLE` options (engine, charset, collation, row format, `AUTO_INCREMENT`, comment).
- [ ] **Diff** (ADR-058 ordering): `ALTER TABLE` combines column, index and key changes into one statement where MySQL allows it; changes MySQL cannot alter in place go through the table-rebuild path. Normalisation of type spellings (`int(11)` vs `int`, display widths, default charset) so a round trip shows no difference.
- [ ] **No transactional DDL:** the runner (ADR-059) knows DDL commits by itself (capability), so a migration script runs statement by statement and the preview says that a failure part-way leaves the earlier statements applied.
- [ ] **Online DDL options:** `ALGORITHM` and `LOCK` exposed in the table dialog and the migration script, with the server's refusal shown as is when an option cannot be honoured.
- [ ] **DDL to model** (`saveslot-schema::read_sql`, Phase 14n) reads MySQL and MariaDB DDL, including `DELIMITER`-wrapped routines.
- [ ] **Dialogs** show the MySQL fields by capability (events, table options, invisible columns).

## Tests

- Snapshot: generated DDL per kind and engine.
- Property: model → DDL → apply → introspect → diff is empty, on both engines.
- Integration: schema compare between two MySQL schemas and between a DDL folder and a live database; a migration that fails part-way reports what was applied.

## Acceptance

Schema compare of two MySQL schemas and two MariaDB schemas produces a script that, applied, leaves no difference; the table dialog creates a table with engine, charset and an online-DDL option on both engines.

## Docs

`docs/user/schema-tools.md`: MySQL and MariaDB notes (no transactional DDL, online DDL options).
