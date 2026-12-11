# Phase 13i: Full-text data search (NAV-4)

| | |
|---|---|
| **Parent** | [Phase 13](phase-13-data-movement.md) §13.8 |
| **Depends on** | Phase 12 (filter by value, to open hits) |
| **Unblocks** | none |
| **Size** | M |

## Goal

Find a value in any table of chosen connections and schemas, and open the matching rows.

## Work

- [ ] Dialog: search text, mode (contains, exact, regex where supported), scope (connections, schemas, tables), column types (text-like by default; numeric, uuid, json opt-in), case sensitivity, max matches per table.
- [ ] Query generation per dialect in `saveslot-core` (`ILIKE` / `~*` on PG and CRDB, `LIKE` with `COLLATE NOCASE` on SQLite, casts for opted-in types), parameterised; tables searched in parallel up to the session limit; respects the statement timeout; cancelable at any point.
- [ ] Results window: table → matching rows (preview) → open the table filtered to the row.

## Tests

- Snapshot of generated queries per dialect and mode.
- Integration on PG, CRDB and SQLite; cancel mid-search leaves every session idle.

## Acceptance

Criterion 6: a search for an email across 500 tables returns hits with previews and can be cancelled at any point.
