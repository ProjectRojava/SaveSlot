# Phase 14h: Types, domains, extensions, partitions and materialized views

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.3, §14.4, §14.5 |
| **Depends on** | 14e |
| **Unblocks** | 14i, 14k, 14l, 14n |
| **Size** | L |

## Goal

Extend the model, the diff engine, the DDL generators and the live property test to the structured kinds beyond the core. SQLite has none of these kinds.

## Work

- [ ] **Model and introspection** on PostgreSQL, and on CockroachDB where it has the kind:
  - Enum types (labels in order), composite types (attributes) and range types.
  - Domains: base type, default, not null, checks.
  - Extensions: version and schema.
  - Materialized views: definition, indexes, storage.
  - Partitioning: strategy, key, partitions and their bounds, default partition. On PostgreSQL this is declarative partitioning; on CockroachDB, whatever S26 decided.
  - Table storage parameters, tablespace, unlogged.
- [ ] **Diff and DDL:**
  - Enum `ADD VALUE` (with `BEFORE`/`AFTER`), placed where S26 found it must run (on its own when the same change uses the new value). Any other enum change is a destructive recreate.
  - Composite `ALTER ATTRIBUTE`; domain constraint changes; extension version updates.
  - Attaching and detaching partitions.
  - Recreating a materialized view repopulates it, or leaves it `WITH NO DATA` if chosen.
- [ ] Extend the random generator and the live property test to these kinds.

## Tests

- Snapshot: DDL for every kind and option.
- Property: diff and apply on live PostgreSQL and CockroachDB, for the kinds each engine has.

## Acceptance

The property test, now including these kinds, passes on PostgreSQL and CockroachDB (seed set per PR, full run nightly).
