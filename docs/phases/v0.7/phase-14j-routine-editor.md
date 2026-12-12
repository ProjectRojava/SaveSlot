# Phase 14j: Routine and trigger editor

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.7 |
| **Depends on** | 14b (runner), Phase 11 |
| **Unblocks** | 14k |
| **Size** | L |

## Goal

A real edit, compile and run loop for functions, procedures, triggers and rules (DBG-2, DBG-3), on engines whose `Capabilities` include them.

## Work

- [ ] **Editor tab:**
  - Signature header and body editor.
  - Highlighting is the editor's SQL highlighting; PL/pgSQL language support is Phase 15 (S21).
- [ ] **Compile.**
  - Runs `CREATE OR REPLACE` through the runner: one transaction, read-only profiles refuse, production profiles confirm.
  - A failed compile leaves the old definition in place.
  - Server errors map to a line and column in the body: PostgreSQL's `position`, `internal_position` and context; CockroachDB's as S26 found.
- [ ] **Run.** A parameter prompt typed from the signature (the Phase 11j parameter dialog), with results in tabs. Procedures with `INOUT` or `OUT` parameters show the values returned.
- [ ] **Indicators.** Unsaved and uncompiled changes are marked.
- [ ] **Local history** of compiled versions, kept in `saveslot.db` until Phase 17's local history replaces it.
- [ ] **Triggers and rules** use the same flow, with the trigger function opened alongside. A SQLite trigger is recreated (drop and create in one transaction).

## Tests

- Unit: mapping server error positions to a line and column in the body.
- Integration:
  - Compile and run on PostgreSQL and CockroachDB; a failed compile leaves the old definition.
  - Edit a SQLite trigger.

## Acceptance

Compiling a function with a body error underlines the right line in the routine editor.

## Docs

`docs/user/routines.md`.
