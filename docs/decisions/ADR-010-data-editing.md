# ADR-010: Safe data editing (Phase 6)

- **Status:** Accepted.

## Model
Edits are **buffered** in a `ChangeSet` (`saveslot-core::edit`) keyed by `RowKey` (the values of the row identity columns from ADR-009). Nothing reaches the server until the user reviews
and applies. `ChangeSet::len()` counts *edited cells + inserted rows + deleted rows* (so editing three cells of two rows is three changes). Editing a cell back to its original value removes the change.

## Planner (pure, property-tested)
`plan(desc, changes, opts)` returns parameterised statements: `$n::text::<type>` for values (`format_type` from `TableDescription`), and **optimistic checks**
`col::text IS NOT DISTINCT FROM $n::text` on every edited column *and* the identity columns, so a row changed by someone else is detected rather than overwritten.
Order: deletes, updates, inserts. Each statement carries `expect_rows` (1 for update/delete); `RETURNING 1::text` / `RETURNING col::text,…` is bounded to the row it touched (inserts return server defaults so the grid can show them).
Generated and `IDENTITY ALWAYS` columns are refused; `DEFAULT` is only allowed on insert. Read-only profiles and non-editable relations refuse to plan.
"Copy as script" renders the same plan with literals (`quote_literal`, `E''` when a backslash is present), using the lexer so `$n` inside strings/comments is never substituted.

## Apply (`saveslot-pg::apply`)
`BEGIN` → each statement, checking the row count (≠ expected ⇒ `Conflict`, naming the change) → `COMMIT`; any error rolls back, so a plan is all-or-nothing.
- **40001** (serialization failure, normal on CockroachDB) retries the *whole* transaction up to 5 attempts, with exponential backoff and jitter; the outcome reports the attempt count.
- **Ambiguous commit** (connection lost at `COMMIT`, SQLSTATE 40003, "result is ambiguous") is **never retried**: the table is refreshed, the changes are kept, and the user is told to check.
- `Chaos` options (`KillBeforeCommit`, `SerializationFailures(n)`) exist so the retry and ambiguity paths are testable; they are off in the app.
- `SessionHandle::apply` refuses read-only sessions before sending `BEGIN`.

## UI
Pending cells are tinted (modified / inserted / deleted-struck / error). New rows are pinned at the top. Inline editor for short single-line values; long, multi-line and JSON values open the inspector in edit mode;
booleans cycle true → false → NULL. NULL and DEFAULT are explicit actions (an empty editor is the empty string). Review dialog shows Changes and SQL tabs; production-tagged profiles require a confirmation checkbox.
Failures are mapped back to the cell/row (conflict, 23502/23514/23505/22P02/23503) and the change set is **kept**. Sorting, filtering, refresh, closing the tab, disconnecting and quitting ask before discarding pending changes.
CockroachDB's hidden `rowid` is fetched as an extra trailing page column (not displayed) so keyless tables stay editable.
Applied statements are written to history with placeholders only (values are not logged).

## Known limits
- A real 40001 could not be provoked deterministically on the test servers; retry is covered via the chaos hook.
- No jump-to-failing-row or per-row "reload" button; no drag-fill or paste of ranges.
- Key handling (type-to-edit, Tab/Shift+Tab, Ctrl+S, Space) is exercised by dispatching actions in tests, not through a real window; the UI has not been visually checked.
