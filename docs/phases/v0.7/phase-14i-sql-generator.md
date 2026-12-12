# Phase 14i: SQL generator

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.5 |
| **Depends on** | 14c, 14d, Phase 13 (extractors) |
| **Unblocks** | Nothing |
| **Size** | M |

## Goal

Generate DDL, and optionally data, for any selection of objects (SC-5, IO-9).

## Work

- [ ] Select any objects (explorer multi-select, a whole schema) → tool window with generated DDL ordered by dependencies, options panel (drops first, `IF NOT EXISTS`, owners, grants, comments, include data as `INSERT`/`COPY`), live regenerate, copy, save to file, open in console.
- [ ] Data inclusion (IO-9) streams through Phase 13 extractors into the same script file.

## Tests

- Snapshot: dependency order and each option.
- Integration: a generated script with data recreates the fixture schema on each engine.

## Acceptance

The script for a whole fixture schema runs without errors on an empty database.
