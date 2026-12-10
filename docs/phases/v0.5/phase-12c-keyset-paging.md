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

- [x] Keyset query builder in `saveslot-core` when the sort is on a row identity, or with the identity appended as a tiebreaker: `WHERE (k1, k2) > ($1, $2) ORDER BY k1, k2 LIMIT n`.
- [x] Backward paging with reversed order; "jump to end" via the reversed query.
- [x] Random access by scrollbar drag: estimate the position, show placeholders, fall back to OFFSET for far jumps with a subtle indicator.
- [x] NULLs in sort keys with `IS NULL` branches and dialect-aware `NULLS FIRST/LAST` defaults.
- [x] Wire into the paged grid (`grid/paged.rs`) and the driver.

## Tests

- Snapshot tests of the builder per dialect (ascending, descending, mixed, nullable keys, composite identity).
- Integration on PG, CRDB, SQLite: a page walk under concurrent inserts neither skips nor duplicates rows with a stable key.

## Acceptance

Criterion 1: scrolling to the end of a 50M-row table stays < 300 ms per page at any depth. Measured by a benchmark run against a generated table (not in CI); CI covers a smaller table and checks the query plan uses the index.

## Implementation notes

- `saveslot-core::keyset`: `key_order(dialect, sort, columns)` is the user's sort plus the primary-key columns it lacks, or `None` (no identity, unknown sort column, SQLite `BLOB` key: blobs travel as `\x…` text SQLite cannot compare back). `build_keyset_query(dialect, request, keys, seek)` with `Seek::{After, Before, End}`; `Dialect::nulls_first_when_ascending` (PG false, CRDB/SQLite true) drives the `IS NULL` branches. Uniform direction over NOT NULL keys uses a row comparison, otherwise the expanded `OR` form.
- Driver: `SessionHandle::fetch_keyset_page` reverses backward/end pages so rows arrive in display order.
- Grid (`grid/paged.rs`): pages of a keyed relation all use the key order (OFFSET pages too, so the two agree). Each fetched page records its first/last key (`bounds`, kept after eviction). A page seeks from a neighbour's boundary; without one, only a page on screen lands by OFFSET, and prefetch pages or pages whose neighbour is in flight wait for that neighbour (`on_page` re-runs `ensure_pages`), so a far jump costs one OFFSET read. `Seek::End` is used only when the exact end is known (the last page's size must be computed).
- Approximate position (ADR-035 §6): each page's boundary records whether its row numbers are anchored. Page 0 and `Seek::End` pages are anchored; an OFFSET landing is not; a seek inherits its neighbour's state. `StatusInfo::approximate_position` reflects the page at the top of the viewport, and the status bar shows "showing about …" with a tooltip.
- Tests: builder unit tests per dialect (`keyset::tests`); conformance `tests/keyset.rs` on PG, CRDB and SQLite: forward and backward walks reproduce the full `ORDER BY` for six sorts (ascending, descending, mixed, nullable) and three page sizes, a composite key walk, a walk under concurrent inserts (no skips, no repeats), and a plan check that keyset pages are index range scans without a sort. UI: `data_ui_tests::scrolling_seeks_by_key_and_a_far_jump_uses_offset_once_and_is_marked_approximate` (PG, CRDB).
- Benchmark (`a_deep_keyset_page_costs_what_the_first_page_costs`, ignored; dev fixture `big`, 1M rows, local containers): PG first page 2.1 ms, keyset at row 990k 2.0 ms, end 1.9 ms, OFFSET at 990k 249 ms; CRDB 2.7 ms, 2.7 ms, 2.8 ms, 587 ms. The 50M-row figure in the acceptance criterion has not been measured.
