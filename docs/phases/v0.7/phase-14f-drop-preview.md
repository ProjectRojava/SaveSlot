# Phase 14f: Drop with dependency preview

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.4 |
| **Depends on** | 14c, 14d |
| **Unblocks** | 14h |
| **Size** | S |

## Goal

Before anything is dropped, show what depends on it (SC-3).

## Work

- [ ] Drop action lists dependents from the model (recursive) and what `CASCADE` would remove; user chooses `RESTRICT` or `CASCADE`; guard rails apply.

## Tests

- Unit: recursive dependents, including cycles.
- UI: the listed dependents and the executed SQL match the chosen `RESTRICT` or `CASCADE`.

## Acceptance

Dropping a table with three dependent views lists all three before running.
