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

- [x] Dialog: search text, mode (contains, exact, regex where supported), scope (connections, schemas, tables), column types (text-like by default; numeric, uuid, json opt-in), case sensitivity, max matches per table. *Scope is the window's connection (schemas and table-name patterns), as for copy; ADR-053 §4.*
- [x] Query generation per dialect in `saveslot-core` (`ILIKE` / `~*` on PG and CRDB, `LIKE` with `COLLATE NOCASE` on SQLite, casts for opted-in types), parameterised; tables searched in parallel up to the session limit; respects the statement timeout; cancelable at any point.
- [x] Results window: table → matching rows (preview) → open the table filtered to the row.

## Tests

- Snapshot of generated queries per dialect and mode.
- Integration on PG, CRDB and SQLite; cancel mid-search leaves every session idle.

## Notes

- **Search data…** is on a database and on a schema in the schema tree. The workspace keeps the search, so reopening it shows the last results.
- SQLite uses `LIKE … ESCAPE '\'` for contains (already case-insensitive for ASCII) and `= … COLLATE NOCASE` for exact; regular expressions are refused there (ADR-053 §2).
- Views are not searched; partitions are searched through their parent.
- A hit opens its table filtered by its key, or by the searched columns when the result has no key (CockroachDB's hidden `rowid`).
- Tests: `saveslot-core::data_search` units with a snapshot of every dialect and mode, column choice, scope and previews; `saveslot-conformance/tests/data_search.rs` (modes, case, escaped wildcards, opted-in numbers, regex, limit per table; a cancel during a never-ending query leaves every session idle) on PG, CRDB and SQLite; `data_search_ui_tests` (results with previews, opening a hit with and without a key) on all three engines.
- User doc: `docs/user/data-search.md`.

## Acceptance

Criterion 6: a search for an email across 500 tables returns hits with previews and can be cancelled at any point. *Measured with `saveslot-conformance/tests/data_search_perf.rs` (Linux on WSL2, release, 4 sessions, 500 tables of 200 rows): SQLite 1.1 s, PostgreSQL 0.6 s, CockroachDB 15.5 s; a cancel after a quarter of the tables returned in under 3 ms with every session idle (ADR-053).*
