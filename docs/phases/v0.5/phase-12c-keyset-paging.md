# Phase 12c: Keyset paging (GR-1)

| | |
|---|---|
| **Parent** | [Phase 12](phase-12-grid-pro.md) §12.3 |
| **Depends on** | 12a (ADR-035) |
| **Unblocks** | 12d (server-side sort composes with keyset) |
| **Size** | M |

## Goal

Tables page by key rather than OFFSET, so any depth costs the same.

## Work

- [ ] Keyset query builder in `saveslot-core` when the sort is on a row identity, or with the identity appended as a tiebreaker: `WHERE (k1, k2) > ($1, $2) ORDER BY k1, k2 LIMIT n`.
- [ ] Backward paging with reversed order; "jump to end" via the reversed query.
- [ ] Random access by scrollbar drag: estimate the position, show placeholders, fall back to OFFSET for far jumps with a subtle indicator.
- [ ] NULLs in sort keys with `IS NULL` branches and dialect-aware `NULLS FIRST/LAST` defaults.
- [ ] Wire into the paged grid (`grid/paged.rs`) and the driver.

## Tests

- Snapshot tests of the builder per dialect (ascending, descending, mixed, nullable keys, composite identity).
- Integration on PG, CRDB, SQLite: a page walk under concurrent inserts neither skips nor duplicates rows with a stable key.

## Acceptance

Criterion 1: scrolling to the end of a 50M-row table stays < 300 ms per page at any depth. Measured by a benchmark run against a generated table (not in CI); CI covers a smaller table and checks the query plan uses the index.
