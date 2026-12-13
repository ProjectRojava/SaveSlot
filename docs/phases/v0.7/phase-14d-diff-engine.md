# Phase 14d: Diff engine

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.4 |
| **Depends on** | 14a (ADR-058), 14c |
| **Unblocks** | 14e |
| **Size** | L |

## Goal

Compare two models and return an ordered, classified list of changes for the core kinds. Pure logic, in the crate ADR-059 chose. 14h and 14i extend it to the other kinds.

## Work

- [ ] `diff(left, right, opts) -> Vec<Change>`, with `Change { kind: Create | Drop | Alter(Vec<AlterOp>), object, destructive, depends_on }`.
- [ ] Normalisation as ADR-058 decides, so the same schema read from two servers, or written by hand, compares equal.
- [ ] **Ordering:**
  - Topological, over the model's dependency edges and the edges a change implies.
  - Dependents are dropped first.
  - Views are dropped and recreated around column type changes they depend on.
  - Foreign keys are added after both tables exist; cycles are broken by adding constraints last.
- [ ] **Destructive changes** are flagged with an explanation: dropping a table or column, narrowing or lossy type changes, `NOT NULL` on an existing column, unique or check constraints on existing data.
- [ ] Rename suggestions as ADR-058 defines them, never applied.
- [ ] Options: ignore column order, owners, grants or comments; limit to chosen schemas.

## Tests

- Unit: ordering on crafted graphs, including foreign-key cycles; every destructive rule; rename suggestions are never applied.
- Property: `diff(a, a)` is empty for every generated schema; the changes for any generated pair come in an order that respects every dependency.

## Acceptance

Crafted model pairs produce the expected changes in an executable order, with destructive ones flagged and explained.

## Implementation notes

- Covers schemas, tables (columns, constraints, indexes, options), sequences and views. Other kinds are skipped
  until 14h and 14i, so an empty result does not yet mean two databases are identical.
- A new table's `Create` carries everything but its foreign keys, which follow as `AddConstraint` changes.
- Live check (not kept as a test): one small schema (tables, keys, checks, a generated column, expression and
  partial indexes, a sequence, two views) created on PostgreSQL 18.7 and CockroachDB v26.4.2 compares as
  different only in its owners. Richer views (casts on columns, subqueries, CTEs) will likely still differ in
  spelling between the two.
- Known limit: casts on literals are ignored, so `1::numeric / 3` and `1 / 3` compare equal.
- Nothing has run the result against a server yet; 14e's property test is the first.
