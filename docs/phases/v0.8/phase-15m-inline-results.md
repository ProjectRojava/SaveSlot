# Phase 15m: Inline results

| | |
|---|---|
| **Parent** | [Phase 15](phase-15-insight.md) §15.7 |
| **Depends on** | 15a (S30: blocks under a line) |
| **Unblocks** | — |
| **Size** | M |

## Goal

An option to see a small result right under the statement that produced it, without leaving the editor (RUN-4).

## Work

- [ ] **If S30 found blocks under a line work** (natively or with a SaveSlot overlay):
  - A setting (off by default) and a per-console toggle: **Show results inline**.
  - After a run, each row result is shown under its statement: the first 10 rows, the column names, the row count and time, and **Open in tab**. Messages and errors show as one line.
  - The block follows its statement while editing and disappears when the statement's text changes or it is run again.
  - Result tabs are still created as today; the inline block is a view of the same result, not a second fetch.
  - Large values are cut with the grid's preview rules (UTF-8-safe).
- [ ] **If S30 found no way:** the item is dropped from v0.8, recorded in the parent doc and the roadmap, and moved to a later version; nothing else in this phase depends on it.

## Tests

- Unit: the preview of a result (rows, cut values) is pure and tested.
- UI: running with the option on shows the block under the right statement; editing the statement removes it; **Open in tab** selects the existing result tab.

## Acceptance

With the option on, running a script with three `SELECT`s shows three blocks under the right statements; with it off, nothing changes.

## Docs

`docs/user/sql-editor.md`: inline results.

## Status

Dropped from v0.8: spike S30 found no block decoration API in the kit, so inline results cannot be built without an upstream change. Recorded in the CHANGELOG; moved to a later version.
