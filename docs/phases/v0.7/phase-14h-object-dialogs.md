# Phase 14h: Other object dialogs

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.3 |
| **Depends on** | 14e, 14f, 14g |
| **Unblocks** | Phase 15 (role dialog) |
| **Size** | L |

## Goal

Create and modify dialogs for the remaining object kinds (SC-2, SC-4).

## Work

- [ ] Other dialogs: view/materialized view (definition editor with analysis + column list preview), index (columns, expressions, method, unique, partial predicate, `CONCURRENTLY` toggle which disables the transaction), sequence, schema, enum/composite/domain types, extension (available versions), function/procedure (opens the routine editor, §14.7), trigger, role (stub for Phase 15).
- [ ] Every dialog has "Copy SQL" and "Open in console" instead of executing.

## Tests

- UI: preview text equals executed text for each dialog (fake session).
- Integration: `CONCURRENTLY` runs outside a transaction.

## Acceptance

Each object kind listed can be created and modified, and the SQL shown is the SQL run.
