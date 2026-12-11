# Phase 13f: Cross-source copy and copy structure (IO-6, SC-12)

| | |
|---|---|
| **Parent** | [Phase 13](phase-13-data-movement.md) §13.5 |
| **Depends on** | 13b (TypeMapper), 13e (load paths) |
| **Unblocks** | none |
| **Size** | M |

## Goal

Copy tables or a query result between any two connections, creating the target with mapped types or appending to an existing one, with constant memory.

## Work

- [ ] Drag one or more tables from the explorer onto another connection or schema; "Copy to…" from a result tab.
- [ ] Dialog: target name, create / append / replace, mapped `CREATE TABLE` preview (columns and key; indexes and FKs optional), type mapping overrides, error policy.
- [ ] Copy structure only (SC-12): the same mapping and DDL preview, no data.
- [ ] Streams through the pipeline into the target's fastest load path; guard rails apply to the target.

## Tests

- Integration: the 3×3 matrix (SQLite, PG, CRDB) copies the type fixture and compares with `EXCEPT` where the types map to themselves.

## Acceptance

Criterion 2: 10M rows PG → SQLite and SQLite → CRDB with < 200 MB RSS growth and PG throughput within 2× of `psql \copy` (benchmark, not in CI).
