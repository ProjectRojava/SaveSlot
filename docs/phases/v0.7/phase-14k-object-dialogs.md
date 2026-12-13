# Phase 14k: Other object dialogs

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.6 |
| **Depends on** | 14g, 14h, 14i, 14j |
| **Unblocks** | Phase 15 (role dialog) |
| **Size** | L |

## Goal

Create and modify dialogs for the remaining object kinds (SC-2, SC-4), built on the table dialog's pattern, and the table dialog's last two tabs.

## Work

- [ ] **Dialogs:**
  - View and materialized view: definition editor with analysis, and a preview of the resulting columns.
  - Index: columns, expressions, method, unique, partial predicate. With the `CONCURRENTLY` toggle the statement runs on its own, outside a transaction, and the dialog says so.
  - Sequence, schema, extension (available versions).
  - Enum, composite and domain types.
  - Function and procedure: open the routine editor (14j) with a template.
  - Trigger: with its function.
  - Role, as a stub for Phase 15: name and attributes only. Passwords are not set here, so none can appear in a preview or in history.
- [ ] **Table dialog:** Partitioning (method, key, partitions with bounds) and Options (storage parameters, tablespace, unlogged, row-level security on and forced).
- [ ] Every dialog offers **Copy SQL** and **Open in console** instead of running, and runs through the runner (14b).

## Tests

- UI (fake session): the preview text equals the executed text, for each dialog.
- Integration: an index with `CONCURRENTLY` is built outside a transaction on PostgreSQL.

## Acceptance

Each kind listed can be created and modified, and the SQL shown is the SQL that runs.

## Docs

`docs/user/schema-tools.md`: a section per dialog.
