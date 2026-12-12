# Phase 14g: Routine and trigger editing

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.7 |
| **Depends on** | Phase 11 |
| **Unblocks** | 14h (function and trigger dialogs) |
| **Size** | L |

## Goal

A real edit, compile and run loop for functions, procedures, triggers and rules (DBG-2, DBG-3).

## Work

- [ ] Routine editor tab: signature header, body editor (PL/pgSQL highlighting via tree-sitter for now), "Compile" runs `CREATE OR REPLACE` in a transaction; server errors map to body line/column (PG `position`/`internal_position` + context).
- [ ] "Run" with a parameter prompt (types from the signature), results in tabs; for procedures with `INOUT`, shows output values.
- [ ] Unsaved/uncompiled indicator; local history of compiled versions (in `saveslot.db` until Phase 17's local history).
- [ ] Triggers and rules use the same flow, with the trigger function opened alongside.

## Tests

- Unit: mapping server error positions to body line and column.
- Integration: compile and run on PostgreSQL and CockroachDB; a failed compile leaves the old definition.

## Acceptance

Compiling a function with a body error underlines the right line in the routine editor.

## Docs

`docs/user/routines.md`.
