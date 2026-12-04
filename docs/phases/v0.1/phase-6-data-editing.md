# Phase 6: Safe Data Editing

| | |
|---|---|
| **Depends on** | Phase 3 (grid, paging), Phase 5 (`TableDescription`, `RowIdentity`) |
| **Unblocks** | Phase 8 |
| **Size** | L |
| **Design refs** | [§7.2 Text values](../../design.md#72-value-representation-text-protocol-first), [§7.4 Quoting](../../design.md#74-identifier-quoting), [§10 Data editing](../../design.md#10-data-editing) |

## Goal

The user can update cells, insert rows, and delete rows in the table data grid. Every change is buffered, reviewable as SQL, applied atomically, and protected against overwriting concurrent changes. On CockroachDB, contention retries happen automatically. Nothing is ever written that the user did not explicitly apply.

## In scope

- `ChangeSet` model and grid integration (editing, tinting, discard)
- `edit::plan` (pure) → parameterized `EditPlan`
- `Session::apply` with transaction, row-count checks, and CRDB retry loop
- Review dialog and "Copy SQL"
- Error mapping back to rows/cells
- Refresh after apply

## Out of scope

- Editing query results from the SQL editor (post-0.1; requires a single-table origin analysis)
- Bulk operations (paste a range into multiple cells is **stretch**; fill-down post-0.1)
- Type-specific pickers (date pickers, enum dropdowns), except boolean toggle and NULL/DEFAULT
- Editing views (even updatable ones)

## Work breakdown

### 6.1 Model (`saveslot-core::edit`)

- [ ] `CellInput = Value(String) | Null | Default`.
- [ ] `RowKey`: identity column values (text cells) from the loaded row. Changes are keyed by `RowKey`, not by grid index, so paging and re-sorting cannot misattribute edits.
- [ ] `RowChange::{Update, Insert, Delete}` (design §10.2). Update keeps the `original` values of edited columns, and Delete keeps the originals of all comparable columns.
- [ ] `ChangeSet` operations: set cell, revert cell, revert row, mark/unmark delete, add new row, remove new row, discard all, and `len()`. Edge rules:
  - Editing a cell back to its original value removes it from the update.
  - Deleting an inserted (not yet applied) row just removes it.
  - Editing an identity (PK) column is **allowed**. The WHERE clause uses the *original* identity, and the SET includes the new value.
- [ ] Property tests: arbitrary sequences of operations keep the `ChangeSet` consistent (no empty updates, no duplicate keys).

### 6.2 Planner (`edit::plan(desc, changeset) -> Result<EditPlan, PlanError>`)

- [ ] Refuse if `desc.row_identity` is `None`, the profile is read-only, or any identity column is missing from the loaded columns.
- [ ] **UPDATE:**
  ```sql
  UPDATE "s"."t" SET "c1" = $1::text::<type_c1>, "c2" = NULL
   WHERE "id" = $2::text::<type_id>
     AND "c1"::text IS NOT DISTINCT FROM $3::text
     AND "c2"::text IS NOT DISTINCT FROM $4::text
  RETURNING 1
  ```
- [ ] **DELETE:** the identity predicate + optimistic checks on all columns except those whose type has no stable text form or is too large to compare (`bytea` > 1 MB, `tsvector`, and others in a deny list). Use `RETURNING 1`.
- [ ] **INSERT:** only the columns that have `Value` / `Null`. Omit `Default` and untouched columns, and use `DEFAULT VALUES` if empty. `RETURNING *` (as text, through the text-format path) so generated values show up.
- [ ] Column type casts use `ColumnDef.type_name` (from `format_type`, so `varchar(20)`, `numeric(10,2)`, arrays, and domains are correct). User-defined types are quoted properly (`"MyEnum"`). Snapshot-test the type-cast rendering.
- [ ] Generated `ALWAYS` / computed columns are rejected in SET and INSERT lists at plan time with a clear error. The grid should already prevent this.
- [ ] Statement order: DELETEs, then UPDATEs, then INSERTs (minimizes unique-constraint conflicts in common swap cases). Document that complex key swaps may still fail.
- [ ] `EditPlan { statements: Vec<PlannedStatement { sql, params: Vec<Option<String>>, origin: ChangeRef, expect_rows: 1 }> }`.
- [ ] `EditPlan::to_literal_script(dialect)` for "Copy SQL": inlines values as properly escaped literals (`quote_literal` semantics, with `E''` when backslashes are present). It is used only for display and copy, never executed.
- [ ] Snapshot tests (`insta`) for every combination: single/composite PK, unique-not-null identity, CRDB `rowid`, NULL/DEFAULT inputs, PK change, quoted identifiers with spaces and quotes, and enum/array/domain types.

### 6.3 Apply (`saveslot-pg`)

- [ ] Run on the table's metadata/data session (or a dedicated edit session if the metadata session is busy). It is serialized with page fetches for that table.
- [ ] Algorithm:
  1. `BEGIN`
  2. For each statement: execute with the text params. Rows returned ≠ `expect_rows` → `ROLLBACK` and return `ApplyError::Conflict { origin }`.
  3. On a DB error → `ROLLBACK` and return `ApplyError::Db { origin, error }`.
  4. `COMMIT` (CRDB can fail at commit with `40001`, which is handled as a retryable error).
- [ ] **Retry loop:** on SQLSTATE `40001` (any server, though it matters mainly for CRDB), retry from step 1 up to 5 attempts with exponential backoff and jitter (10 ms → 500 ms). Use `SAVEPOINT cockroach_restart` only if it measurably helps; it is not required for correctness. Report the attempt count in the result.
- [ ] Ambiguous commit (connection dropped during `COMMIT`, or CRDB `40003` / `result is ambiguous`) → `ApplyError::Ambiguous`. The UI tells the user that the changes may or may not have been applied and reloads the page. **Never auto-retry an ambiguous commit.**
- [ ] Respect read-only mode in addition to the server enforcement: refuse before `BEGIN`.
- [ ] Record each applied statement in history with placeholders only (design §8.4).

### 6.4 Grid integration (`saveslot-app`)

- [ ] The `ChangeSet` lives in the `PagedTableDelegate` (Phase 3), so `render_td` can show pending values and states directly.
- [ ] Enter edit mode with `TableEvent::DoubleClickedCell`, or the `EditCell` action (`Enter` / `F2`) in the `DataGrid` key context, or by typing on a selected cell (the typed text replaces the value). `render_td` then renders a GPUI Kit `Input` (one shared `InputState` entity, focused) in place of the cell text. Enter commits to the change buffer, Esc cancels, and Tab/Shift+Tab moves to the next/previous cell. The exact focus behavior inside `DataTable` was validated in Phase 0 spike S6.
- [ ] Multi-line, long, or JSON values → the cell inspector in edit mode (the Phase 3 inspector with its `Editor` made editable, plus "Format JSON" and "Validate JSON" buttons when the column is json/jsonb).
- [ ] Booleans: Space toggles true → false → NULL (NULL only if nullable).
- [ ] Actions in the `DataGrid` context, also listed in the delegate's `context_menu` so the menu shows the shortcuts: `SetNull` (`Ctrl+Shift+N`; disabled on NOT NULL columns), `SetDefault` (insert rows; only if the column has a default), `RevertCell`, `RevertRow`, `DeleteRow` (`Ctrl+Delete`), and `InsertRow` (`Ctrl+Insert` / toolbar "+").
- [ ] New rows appear pinned at the top of the grid (the delegate puts them before paged rows in `rows_count` / `render_td`) with `+` in the row-number column. Columns with defaults show a dim `DEFAULT` placeholder.
- [ ] Styling through the shared `render_cell(…, edit_state)` from Phase 3: modified (amber tint), inserted (green), deleted (red + strike), and error (red border + `tooltip` with the error).
- [ ] Toolbar: `N pending changes` · **Review & apply** (the `ApplyChanges` action, `Ctrl+S`) · **Discard** (with an `AlertDialog` confirmation).
- [ ] Read-only grid (no identity, view, or read-only profile): edit actions do nothing except push a one-time notification explaining why, and the banner from Phase 5 is visible.
- [ ] Guard rails: changing the sort or filter, closing the tab, switching tables, disconnecting, or quitting the app with pending changes → an `AlertDialog` "Apply / Discard / Cancel". App quit uses GPUI's quit/should-close hooks on the window so the prompt appears before the window closes.
- [ ] Changes survive page eviction. Edited rows keep their edited values even when their page scrolls out and back in.

### 6.5 Review dialog

- [ ] Opened with `window.open_dialog`. A **Changes** tab lists changes grouped by type, each with the target row identity and a before → after diff per column.
- [ ] A **SQL** tab: the parameterized statements in a read-only `Editor` + parameter values. A "Copy as script" button calls `to_literal_script`.
- [ ] **Apply** (primary) and **Cancel**. On a production-tagged profile, Apply requires an explicit confirmation checkbox ("I'm changing data in PROD").
- [ ] On success: a success notification "Applied 7 changes (1 retry)", re-fetch affected pages, merge `RETURNING` rows for inserts, clear the change set, and emit a `RowsChanged` event (estimate invalidation).
- [ ] On failure: keep the change set intact. Mark the failing change in red with the error, and jump to it. Conflict → offer "Reload this row" (discards that row's change after showing the server's current values).

## Acceptance criteria

1. Edit 3 cells across 2 rows, insert 1 row (with a DEFAULT uuid PK), and delete 1 row → Review shows 5 changes → Apply → all are persisted (verified via a query tab), the inserted row shows its generated id, and pending is 0. Works on PG and CRDB.
2. **Concurrency:** load a row, change it from another session, then edit the same column in the grid and Apply → conflict reported, nothing applied (also not the other unrelated changes in the same apply), and the conflicting row is highlighted.
3. A constraint violation (e.g. NOT NULL, FK, check) → rollback, the error is shown on the specific cell/row, and the change set is preserved.
4. **CRDB contention:** an integration test that forces `40001` (two concurrent transactions on the same rows) → apply succeeds after a retry, and the success notification reports the retry.
5. Tables without identity, views, and read-only profiles cannot be edited, and the reason is visible.
6. A PK change: change `id` 5 → 500 → the row is updated (not duplicated).
7. Values round-trip exactly: edit and re-save a `numeric(20,10)`, a `float8` with full precision, `timestamptz`, `interval`, `jsonb`, `int[]`, `bytea` (hex), and text with emoji / newlines / quotes / backslashes without unintended changes. Re-opening shows identical text.
8. Quitting with pending changes prompts.
9. Copy-as-script output runs successfully in `psql` / `cockroach sql` and produces the same result.

## Testing

- Unit / snapshot: planner for all cases in §6.2. Property tests for `ChangeSet`. Literal escaping (`quote_literal`) against a server-side `quote_literal()` comparison in integration.
- Integration (both DBs): apply happy path, conflict, constraint errors, ambiguous-commit simulation (kill the connection between the last statement and COMMIT using a test hook), the `40001` retry, and the type round-trip matrix from acceptance criterion 7.
- UI (GPUI test harness): dispatch `EditCell` / typing / `SetNull` / `RevertCell` / `DeleteRow` / `InsertRow` against a delegate with a fake session, and assert the `ChangeSet`. Also cover the navigate-away guard and apply success/failure.

## Risks

- **Text round-trip mismatches** (float formatting, `numeric` trailing zeros, timezone conversions) causing false conflicts: mitigated by deterministic session settings (design §6.5) and the round-trip matrix test. If a type is problematic, exclude it from optimistic checks (like the large-type deny list) and document it.
- **Unique-key swap ordering** (swapping values between two rows) fails because constraints are not deferred. Document it. Workaround: two applies.
- **Lost edits on crash:** the change set is in memory only for v0.1. Persisting drafts is post-0.1.

## Definition of done

The acceptance criteria pass on all CI DB versions, the planner snapshot suite and the type round-trip matrix are green, and `docs/user/editing-data.md` explains the safety model (buffering, optimistic checks, retries, ambiguous commits).
