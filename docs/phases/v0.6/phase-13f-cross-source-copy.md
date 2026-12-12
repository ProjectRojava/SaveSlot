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

- [x] Drag one or more tables from the explorer onto another connection or schema; "Copy to…" from a result tab. *A window shows one connection, so a table is dragged onto a schema of the same tree; the dialog's target picker lists every saved connection instead (ADR-051 §7). "Copy tables to…" on a schema copies all its tables.*
- [x] Dialog: target name, create / append / replace, mapped `CREATE TABLE` preview (columns and key; indexes and FKs optional), type mapping overrides, error policy.
- [x] Copy structure only (SC-12): the same mapping and DDL preview, no data.
- [x] Streams through the pipeline into the target's fastest load path; guard rails apply to the target.

## Tests

- Integration: the 3×3 matrix (SQLite, PG, CRDB) copies the type fixture and compares with `EXCEPT` where the types map to themselves.

## Notes

- The DDL runs inside the load's transaction (`LoadSpec::setup_sql`/`finish_sql`); indexes are built after the rows; foreign keys are added last and a failure becomes a note (ADR-051).
- Tests: `saveslot-core::table_copy` units; `saveslot-transfer/tests/copy_matrix.rs` (the type fixture across all nine engine pairs compared column by column with `EXCEPT`, and Replace/Append/bad rows under each policy); `copy_ui_tests` (within a connection on PG and CRDB, into another saved SQLite connection, read-only target refused).
- Benchmark (`copy_perf.rs`, ignored, WSL2 laptop, 10M rows): PG → SQLite 5.1 s with RSS +13 MB; SQLite → CRDB 39.7 s with RSS +10 MB; reading the PG side 5.7 s against `psql \copy` 3.0 s (1.9×). Criterion 2 met.

## Acceptance

Criterion 2: 10M rows PG → SQLite and SQLite → CRDB with < 200 MB RSS growth and PG throughput within 2× of `psql \copy` (benchmark, not in CI).
