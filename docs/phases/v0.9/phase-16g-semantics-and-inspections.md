# Phase 16g: Semantics, completion and inspections

| | |
|---|---|
| **Parent** | [Phase 16](phase-16-mysql-mariadb.md) §16.4 |
| **Depends on** | 16f; 16d (model for resolution) |
| **Unblocks** | — |
| **Size** | M |

## Goal

Completion, resolution, find usages and inspections understand MySQL's name rules, so the editor is as helpful on a MySQL script as on a PostgreSQL one, and warns about the mistakes that are specific to MySQL.

## Work

- [ ] **Resolution** (`saveslot-lang`):
  - Case sensitivity of schema and table names from `lower_case_table_names` in `ServerInfo`; columns are always case-insensitive.
  - Schema-qualified names (`db.table`); `USE db` in the script pre-pass changes the default schema for the statements after it.
  - User and system variables known to the analysis, not reported as unresolved.
- [ ] **Completion** for MySQL syntax: table options, index hints, `ON DUPLICATE KEY UPDATE` columns, JSON paths after `->`.
- [ ] **Inspections** (ADR-073 framework): the engine-agnostic set enabled for both dialects where it applies; new:
  - A statement that commits implicitly inside an open transaction (with 16e's classification).
  - Non-aggregated column with `ONLY_FULL_GROUP_BY` off in the server's `sql_mode`.
  - Syntax the connected version does not support (the version inspection extended with MySQL and MariaDB versions).
- [ ] **Completion budget** on the 10k-table MySQL fixture (16d), the same budget as PostgreSQL.

## Tests

- Unit: resolution with each `lower_case_table_names` value; `USE` pre-pass; each new inspection with five positive and five negative fixtures.
- Performance: completion latency on the 10k-table fixture.

## Acceptance

Parent criterion 2, completion half: the completion budget is met on the 10k-table MySQL fixture; the new inspections pass their fixtures.

## Docs

`docs/user/inspections.md` regenerated (the new inspections); `docs/user/mysql-mariadb.md`: name case rules.
