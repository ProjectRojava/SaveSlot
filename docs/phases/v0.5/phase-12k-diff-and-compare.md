# Phase 12k: Diff viewer and result compare (RUN-5)

| | |
|---|---|
| **Parent** | [Phase 12](phase-12-grid-pro.md) §12.11 |
| **Depends on** | Phase 11 (result tabs) |
| **Unblocks** | Phase 14 (text diff) |
| **Size** | M |

## Work

- [ ] Row diff in `saveslot-core`: match by chosen key columns or by position; added/removed/changed with cell-level changes.
- [ ] `DiffView` component: two panes, aligned rows, colouring, cell highlights, next/previous difference; generic over rows of cells so Phase 14 can diff text.
- [ ] Compare two result tabs; summary "12 changed, 3 added, 1 removed".

## Tests

- Unit/property: diff by key and by position.
- UI: compare two result tabs and navigate differences.

## Implementation notes

- Core (ADR-045): `row_diff` (`DiffSide`, `DiffMatch::{Position, Key}`, `diff_rows`, `RowDiff` with matched columns, aligned `DiffRow`s and `DiffSummary`, `next_difference`). Exact text equality, NULL = NULL; repeated keys matched in order and counted. Unit tests and property tests (every row once and in order, counts add up, a shuffled copy has no differences by key).
- `DiffView` (`diff_view.rs`): built from a `DiffModel` of lines of cells, independent of results; one `uniform_list` draws both halves; summary bar, previous/next buttons, F7 / Shift+F7 in key context `DiffView`.
- Console (`query_tab/compare.rs`): "Compare with another result…" in the results strip opens a dialog (other result, by key columns with `id` preselected, or by position); the diff runs on a background thread and opens as a `ResultBody::Diff` tab.
- Tests: UI `comparing_two_results_counts_and_steps_through_the_differences` (SQLite, always runs).
- Not verified: nothing here has been seen in a real window. The dialog was only opened, not clicked through (the test calls `compare_results` directly), and navigation was driven by method calls, not F7. Wide results are clipped on the right.
