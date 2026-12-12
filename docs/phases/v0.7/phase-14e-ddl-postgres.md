# Phase 14e: DDL for PostgreSQL and CockroachDB

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.5 |
| **Depends on** | 14b (statement type), 14c, 14d |
| **Unblocks** | 14f, 14g, 14h, 14i |
| **Size** | L |

## Goal

Turn the core kinds and their changes into formatted DDL for PostgreSQL and CockroachDB, and prove it against live servers. This sets up the generator trait and the property test that 14f, 14h and 14i extend.

## Work

- [ ] **Generator per dialect,** returning statements (ADR-059):
  - Operations: `create`, `drop` (with `CASCADE`), `alter(change)`, `comment`.
  - Options: `IF [NOT] EXISTS`, schema qualification, quoting policy, owners, comments.
  - Output goes through the Phase 11 formatter.
- [ ] **Coverage:**
  - Schemas.
  - Tables: columns, defaults, identity, generated columns, constraints, comments.
  - Indexes: method, partial, `INCLUDE`, expressions, and `CONCURRENTLY` as an option whose statement runs on its own.
  - Sequences.
  - Views: `CREATE OR REPLACE` when the change allows it, otherwise drop and create with their dependents.
- [ ] **CockroachDB** as S26 found:
  - Hash-sharded indexes and column families.
  - A change it cannot make in place is reported as unsupported with the reason, never skipped silently.
- [ ] **Existing DDL code.** Replace or rebuild `describe::format_pg_ddl` and `table_copy::copy_ddl` as ADR-059 decided; the DDL tab shows the generator's output.
- [ ] **Live property test** in `saveslot-conformance`:
  - Take a random pair (a, b), create `a` in a fresh test schema, apply `diff(a, b)`, introspect, and compare with `b` after normalisation.
  - A small seed set runs per PR; the full run is nightly, with the pair count S26 justified.
  - Test schemas use the `phase14_` prefix and are dropped afterwards.

## Tests

- Snapshot: DDL for every core kind and option combination, per dialect.
- Property: diff and apply on live PostgreSQL and CockroachDB (seed set per PR, full run nightly).

## Acceptance

1. The nightly property test passes on PostgreSQL and CockroachDB for the core kinds.
2. The DDL tab's output for the fixture schema runs on an empty database and introspects to the same model.
