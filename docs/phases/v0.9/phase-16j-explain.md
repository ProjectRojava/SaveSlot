# Phase 16j: Explain

| | |
|---|---|
| **Parent** | [Phase 16](phase-16-mysql-mariadb.md) §16.5 |
| **Depends on** | 16b; Phase 15j–15l (plan model and views) |
| **Unblocks** | 16k (top statements open a plan) |
| **Size** | M |

## Goal

Explain and Explain Analyze work on MySQL and MariaDB with the same plan tab, advice, diagram, flame graph and compare as on PostgreSQL, and analysing a write never changes data.

## Work

- [ ] **Explain requests** (`saveslot-core::plan::explain_request`): MySQL `EXPLAIN FORMAT=JSON` and `EXPLAIN ANALYZE` (tree text, 8.0.18+); MariaDB `EXPLAIN FORMAT=JSON` and `ANALYZE FORMAT=JSON`.
- [ ] **Parsers** into the normalised `Plan` (ADR-075): MySQL JSON, MySQL tree text, MariaDB JSON. Unknown fields go to `extra`; parsers never panic on mutated input.
- [ ] **Safe Explain Analyze** (ADR-075) by capability: MySQL and MariaDB execute the statement, so a write is wrapped in `BEGIN … ROLLBACK` or a savepoint; statements that commit implicitly are refused with the reason. On versions without `EXPLAIN ANALYZE` the action is refused, not hidden.
- [ ] **Advice** rules mapped onto MySQL operations (full table scan, filesort, temporary table, misestimate where actuals exist).
- [ ] **Fixtures:** plans captured from every supported version, committed per engine and version.

## Tests

- Snapshot: each parser over its corpus.
- Property: parsers on mutated input never panic.
- Integration: Explain Analyze of an `UPDATE` leaves a checksum unchanged on both engines, outside and inside an open transaction.

## Acceptance

Parent criterion 5, plan half: the plan view renders plans from both engines on every supported version.

## Docs

`docs/user/query-performance.md`: MySQL and MariaDB formats and what Explain Analyze runs.
