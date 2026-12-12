# Phase 14c: DDL generator for PostgreSQL and CockroachDB

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.2 |
| **Depends on** | 14b |
| **Unblocks** | 14d, 14e, 14f, 14h, 14i, 14k |
| **Size** | XL |

## Goal

Turn model objects and changes into formatted DDL for PostgreSQL and CockroachDB, and prove it against live servers.

## Work

- [ ] `DdlGenerator` trait per dialect: `create(obj)`, `drop(obj, cascade)`, `alter(change)`, `comment(obj)`, `grant(…)`; options (`IF [NOT] EXISTS`, owner, grants, comments, schema qualification, quoting policy); output formatted by the Phase 11 formatter.
- [ ] Coverage: tables (columns, defaults, identity/generated, constraints, partitioning, storage params, RLS), views, materialized views, indexes (method, partial, include, expressions), sequences, schemas, types (enum add value, composite, range), domains, functions/procedures, triggers, extensions, comments, grants.
- [ ] Property test against live databases: random schema pairs (a, b) from a generator → apply `diff(a, b)` DDL to a database at `a` → introspect → equals `b` (modulo normalized fields). Runs nightly on PG and CRDB, per-PR on a small seed set.

## Tests

- Snapshot: DDL output for every object kind and option combination.
- Property: diff/apply on live PostgreSQL and CockroachDB (seed set per PR, full run nightly).

## Acceptance

The live-database diff property test passes nightly on PostgreSQL and CockroachDB for 1,000 random schema pairs.
