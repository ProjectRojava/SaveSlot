# Phase 14i: Routines, triggers, rules, policies and grants

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.3, §14.4, §14.5 |
| **Depends on** | 14e, 14f, 14h |
| **Unblocks** | 14k, 14l, 14n |
| **Size** | L |

## Goal

Extend the model, the diff engine and the DDL generators to the kinds defined by source text, and to access control. After this, every kind in scope is covered and the full property test runs.

## Work

- [ ] **Model and introspection:**
  - Functions and procedures, keyed by their argument types.
  - Triggers on PostgreSQL, on CockroachDB where `Capabilities` say it has them, and on SQLite.
  - Rules, row-level security policies, and row-level security enabled and forced.
  - Owners and grants on every kind, including column grants.
- [ ] **Diff:**
  - Routine sources compared after the normalisation ADR-058 set for bodies.
  - A signature change is a drop and create, with its dependents.
  - Triggers and rules are recreated when changed.
  - Grants become `GRANT`/`REVOKE` for the difference only; owner changes become `ALTER … OWNER TO`.
- [ ] **DDL** for all of the above, including SQLite triggers.
- [ ] The random generator covers every kind in scope, and the nightly run uses it.

## Tests

- Snapshot: DDL for every kind and option, per dialect.
- Property: diff and apply on live PostgreSQL, CockroachDB and SQLite.

## Acceptance

The live diff property test passes nightly on PostgreSQL and CockroachDB for 1,000 random schema pairs, and on SQLite for its supported subset.
