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

- [ ] Per-column generators chosen from type and name: sequence, random range, from list, pattern, `fake` generators (names, emails, addresses, lorem, dates in range), NULL ratio, unique flag.
- [ ] FK-aware: sample existing referenced keys; optional generation across related tables in FK order.
- [ ] Preview 20 rows; generate N rows through the import load path. Refused on read-only profiles; confirmation on production.

## Tests

- Unit and property: generators respect type, range, NULL ratio and uniqueness; FK ordering is topological.
- Integration on PG, CRDB and SQLite: generated rows satisfy every constraint of a fixture schema with FKs.

## Acceptance

Generating 100k rows into a fixture schema with FKs succeeds on all three engines with no constraint errors.
