# Phase 14d: DDL generator for SQLite

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.2 |
| **Depends on** | 14b, 14c (trait) |
| **Unblocks** | 14e, 14f, 14h, 14i, 14k |
| **Size** | M |

## Goal

DDL for SQLite, including the table rebuild needed where `ALTER` cannot do the job.

## Work

- [ ] `DdlGenerator` for SQLite: tables, views, indexes, triggers.
- [ ] 12-step table rebuild for unsupported `ALTER`s, generated, labeled and shown explicitly so users see every step.
- [ ] Extend the live diff property test to the SQLite supported subset.

## Tests

- Snapshot: DDL output for every supported kind and option, including rebuild scripts.
- Property: diff/apply on SQLite; a rebuild keeps rows, indexes, triggers and foreign keys.

## Acceptance

The diff property test passes on SQLite for its supported subset.
