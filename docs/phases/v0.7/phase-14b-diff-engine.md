# Phase 14b: Diff engine

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.2 |
| **Depends on** | 14a (diff ADR), Phase 10, Phase 11 (formatter) |
| **Unblocks** | 14c, 14d, 14k |
| **Size** | L |

## Goal

Compare two schema models and return an ordered, classified list of changes. Pure logic in `saveslot-model::diff`.

## Work

- [ ] `diff(left, right, opts) -> Vec<Change>`; `Change { kind: Create | Drop | Alter(Vec<AlterOp>), object, destructive: bool, depends_on }`.
- [ ] Ordering: topological over dependency edges; drops of dependents before alters; views dropped/recreated around column type changes they depend on; FKs added after both tables exist.
- [ ] Destructive classification: drop table/column, type narrowing, `NOT NULL` on existing column, unique on existing data → flagged with explanation.

## Tests

- Unit: dependency ordering on crafted graphs (cycles via FKs resolved by deferring constraint creation).
- Unit: every destructive rule, and rename suggestions that are never applied automatically.
- Property: `diff(a, a)` is empty for every fixture.

## Acceptance

Crafted model pairs produce the expected changes in an executable order, with destructive ones flagged and explained.
