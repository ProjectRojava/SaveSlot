# ADR-045: Row diffs match by key or position and compare exact text; `DiffView` draws aligned lines of cells

- **Status:** Accepted (Phase 12k). Phase 14's text mode extends `DiffView`.

## Context

Phase 12k compares two query results (RUN-5) and introduces the `DiffView` component that later phases reuse for text (schema compare, local history, plan comparison). Questions:

1. How rows are paired, and what happens with keys that repeat or are NULL.
2. How columns that differ between the two results are handled.
3. What "equal" means for two cells.
4. How the two panes stay aligned, and where the work runs.

## Decision

- **Matching** (`saveslot_core::row_diff`): by chosen key columns or by position. Key columns are named and must exist exactly once in both results; the dialog offers the columns both results share and preselects `id` when both have it (otherwise position). NULL is a key value like any other (matched as `IS NOT DISTINCT FROM`). Repeated keys are matched in order of appearance and counted, and the summary says so, rather than refusing the comparison.
- **Columns** are matched by name; the k-th column of a name pairs with the k-th of that name on the other side. A column on one side only is shown, empty on the other side, and not compared.
- **Equality is exact text**, NULL equal to NULL: values are compared as the server sent them, so `1.0` and `1.00`, or the same timestamp in two time zones, differ. A typed comparison would hide differences that matter when comparing environments or versions; users who want looser equality can cast in SQL.
- **Alignment:** left rows keep their order; right rows keep theirs; a right-only row is placed after the last row it follows on the right. Property tests check that every row appears exactly once, in order, and that the counts add up.
- **`DiffView`** takes a `DiffModel` of lines (`change`, the left and right cells per comparison column, which cells changed) and knows nothing about results, so a text diff is a one-column model. One `uniform_list` draws both halves of a line, so they always scroll together; F7 / Shift+F7 and the bar buttons step through differences without wrapping.
- **Compare two results** opens the comparison as a result tab (title "A ↔ B"), a snapshot of both results. The diff and the display cells are built on a background thread.

## Consequences

- Comparing a result with itself shuffled, by key, shows no differences; by position it shows the reordering.
- Each half shows as many columns as fit; wide results are cut off on the right (no horizontal scrolling yet).
- A comparison does not follow later runs; like other results it is replaced by the next run unless pinned.
