# Phase 14f: DDL for SQLite and the table rebuild

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.5 |
| **Depends on** | 14e |
| **Unblocks** | 14g, 14i |
| **Size** | M |

## Goal

DDL for SQLite's core kinds, including the table rebuild needed where `ALTER TABLE` cannot do the job.

## Work

- [ ] Generator for SQLite: tables, indexes and views (triggers follow in 14i).
- [ ] Changes SQLite can make in place stay in place: add column, rename table, rename column, and drop column where SQLite allows it.
- [ ] **Table rebuild** for everything else: the documented 12-step procedure (new table, copy rows, drop, rename, then recreate indexes, triggers and views), generated as labelled statements so users see every step.
- [ ] **Foreign keys during a rebuild.** `PRAGMA foreign_keys` does nothing inside a transaction, so the statement that switches enforcement off is placed before `BEGIN` and the one that switches it back on after `COMMIT` (the runner, 14b). The rebuild itself runs in one transaction, `PRAGMA foreign_key_check` runs before its `COMMIT`, and any violation rolls it back.
- [ ] Extend the property test to SQLite's supported subset.

## Tests

- Snapshot: DDL for every supported kind and option, including rebuild scripts.
- Property: diff and apply on SQLite; a rebuild keeps rows, indexes, triggers, views and foreign keys.
- Integration: a rebuild that would break a foreign key rolls back and leaves the table as it was.

## Acceptance

1. The property test passes on SQLite for its supported subset.
2. Rebuilding a table that other tables reference keeps every row, and `foreign_key_check` reports nothing afterwards.
