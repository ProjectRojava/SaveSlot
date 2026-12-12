# Phase 13j: Test data generator (GR-16)

| | |
|---|---|
| **Parent** | [Phase 13](phase-13-data-movement.md) §13.9 |
| **Depends on** | 13e (load path) |
| **Unblocks** | none |
| **Size** | M |

## Goal

Fill a table with realistic test rows that respect its types, constraints and foreign keys.

## Work

- [x] Per-column generators chosen from type and name: sequence, random range, from list, pattern, `fake` generators (names, emails, addresses, lorem, dates in range), NULL ratio, unique flag. *Built in rather than the `fake` crate, with a seeded generator (ADR-054 §2–3).*
- [x] FK-aware: sample existing referenced keys; optional generation across related tables in FK order.
- [x] Preview 20 rows; generate N rows through the import load path. Refused on read-only profiles; confirmation on production.

## Tests

- Unit and property: generators respect type, range, NULL ratio and uniqueness; FK ordering is topological.
- Integration on PG, CRDB and SQLite: generated rows satisfy every constraint of a fixture schema with FKs.

## Notes

- **Generate test data…** is on a table in the schema tree. The task kind is "Test data".
- Uniqueness covers the primary key, every unique key (composite ones too) and columns ticked unique, within the run. Unique text gets a run tag and row number. `CHECK` constraints are not read (ADR-054).
- Foreign keys sample up to 10,000 existing keys; **Also fill the tables it references** fills the referenced tables transitively first, in foreign-key order, and refuses cycles by name.
- Fixed along the way: none.
- Tests: `saveslot-core::test_data` units and a proptest (type, range, length, NULL share and uniqueness of every generator), snapshots of the suggestions, parameter round trips, composite keys and their exhaustion, FK pools, `fk_order`; `saveslot-transfer/tests/test_data.rs` (the fixture schema filled in FK order with every FK checked, a second run continuing the keys, an empty parent refused with nothing kept, referenced tables filled first) on PG, CRDB and SQLite; `test_data_ui_tests` (preview, background run with the parent, read-only and production guards) on all three engines.
- User doc: `docs/user/test-data.md`.

## Acceptance

Generating 100k rows into a fixture schema with FKs succeeds on all three engines with no constraint errors. *Measured with the ignored benchmark in `saveslot-transfer/tests/test_data.rs` (Linux on WSL2, release): 100,000 orders and 100,000 order items (with 50,000 customers and products) in FK order, every constraint and foreign key checked afterwards. SQLite 0.7 s, PostgreSQL 2.2 s, CockroachDB 7.2 s (ADR-054).*
