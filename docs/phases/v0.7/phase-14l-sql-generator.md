# Phase 14l: SQL generator

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.8 |
| **Depends on** | 14h, 14i, Phase 13 (pipeline, extractors) |
| **Unblocks** | Nothing |
| **Size** | M |

## Goal

Generate DDL, and optionally data, for any selection of objects (SC-5, IO-9).

## Work

- [ ] Select any objects (explorer multi-select, or a whole schema) to open a tool window with their DDL in dependency order.
- [ ] **Options:** drops first, `IF NOT EXISTS`, owners, grants, comments, and data as `INSERT` or `COPY`. The script regenerates as options change.
- [ ] **Output:** copy, save to a file, or open in a console. Nothing runs from here.
- [ ] **Data (IO-9)** streams through the Phase 13 pipeline into the same script file, with bounded memory, progress and cancel.

## Tests

- Snapshot: dependency order, and each option.
- Integration: a generated script with data recreates the fixture schema on each engine.

## Acceptance

The script for a whole fixture schema, with data, runs without errors on an empty database of the same engine, and comparing the result with the source reports no differences.

## Docs

`docs/user/schema-tools.md`: generating SQL.
