# Load More Results Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A console result that was cut off at the row limit can load more rows in place, with one click.

**Architecture:** The result's statement runs again through the existing `SessionHandle::execute` with a higher `max_rows`; no driver changes. The limit arithmetic is pure and lives in `saveslot-core`. A new child module of `query_tab` decides availability and does the load, reusing `RunState`, so Cancel, the timer and the "already running" guards work unchanged.

**Tech Stack:** Rust 2024, GPUI Kit `=0.12.0`, Fluent strings in `crates/saveslot-app/locales/en-US.ftl`.

**Spec:** `docs/superpowers/specs/2026-12-29-load-more-results-design.md`

## Global Constraints

- Target v0.11: do not start on the `v0.10` branch, whose features are frozen. No git worktrees.
- Commit only when the owner asks; tasks end with a check, not a commit.
- At most 100,000 rows in a result.
- Branch on `Capabilities`, never on `EngineKind`. No `unwrap`/`expect` on server data.
- UI text is sentence case and goes through `t!`.
- Every task's change updates `CHANGELOG.md`. The user-facing line is added in Task 3; Tasks 1 and 2 add to one `### Internal` line.
- Before calling the work done: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `./scripts/check-deps.sh`, `./scripts/trim-target.sh`. Run the new UI tests three times.

## Review Focus

1. A result pinned from another database: loading must not run its statement in the console's current one. (Task 2)
2. A cell edited while rows load: the edit survives and the loaded rows are dropped. (Task 2)
3. The table changed since the run, so `SELECT *` has other columns: the old rows stay and the user is told. (Task 2)
4. The result is closed while it loads: no panic, and no other result changes. (Task 2)
5. Applying an edit after loading 2,000 rows: the result still has 2,000, not 1,000. (Task 2)

## Files

| File | Responsibility |
|---|---|
| `crates/saveslot-core/src/paging.rs` | `MAX_RESULT_ROWS`, `next_row_limit` |
| `crates/saveslot-store/src/settings.rs` | Clamp with `MAX_RESULT_ROWS` instead of the literal |
| `crates/saveslot-app/src/grid/result.rs` | `ResultSetDelegate::replace_rows` |
| `crates/saveslot-app/src/query_tab/load_more.rs` (new) | Availability, the load, the footer part |
| `crates/saveslot-app/src/query_tab.rs` | New result field, footer wiring |
| `crates/saveslot-app/src/query_tab/result_edit.rs` | Row limit of the re-run after apply |
| `crates/saveslot-app/src/load_more_ui_tests.rs` (new; `mod` in `main.rs`) | UI tests |

---

### Task 1: Limits, and replacing rows in the grid

**Files:**
- Modify: `crates/saveslot-core/src/paging.rs`, `crates/saveslot-store/src/settings.rs:311`, `crates/saveslot-app/src/grid/result.rs`
- Test: the `tests` modules of `paging.rs` and `result.rs`

**Interfaces:**
- Produces:
  - `saveslot_core::paging::MAX_RESULT_ROWS: usize = 100_000`
  - `saveslot_core::paging::next_row_limit(loaded: usize, step: usize) -> Option<usize>`
  - `ResultSetDelegate::replace_rows(&mut self, rs: Arc<ResultSet>, dialect: &dyn Dialect)`
  - `ResultSetDelegate::same_columns(&self, rs: &ResultSet) -> bool`

- [ ] **Step 1: Write the failing core test**

```rust
#[test]
fn the_next_limit_grows_by_a_step_and_stops_at_the_maximum() {
    assert_eq!(next_row_limit(1_000, 1_000), Some(2_000));
    assert_eq!(next_row_limit(2_000, 500), Some(2_500));
    assert_eq!(next_row_limit(99_500, 1_000), Some(100_000));
    assert_eq!(next_row_limit(100_000, 1_000), None);
    assert_eq!(next_row_limit(1_000, usize::MAX), Some(100_000));
    assert_eq!(next_row_limit(1_000, 0), Some(1_001));
}
```

- [ ] **Step 2:** Run `cargo test -p saveslot-core the_next_limit`. Expected: does not compile, `next_row_limit` not found.
- [ ] **Step 3:** Implement both items (a step of 0 counts as 1; saturating addition) (`lib.rs` already re-exports all of `paging`), and use the constant in the settings clamp.
- [ ] **Step 4:** Run `cargo test -p saveslot-core -p saveslot-store`. Expected: pass.
- [ ] **Step 5: Write the failing grid tests** in `result.rs`, with a one-column `int4` result set (OID 23):

```rust
// `replaced_rows_keep_the_sort_and_the_filters`
// rows 3, 1, 2; sort ascending; filter `>` on the value 1; then replace with 3, 1, 2, 5, 4
assert_eq!(shown(&d), ["2", "3", "4", "5"]);
assert_eq!(d.value_filters().count(), 1);
assert!(d.selection().focus().is_none());

// `replaced_rows_draw_the_new_values`: draw row 0 through `shown_cell`, replace, draw again
// and assert that the cell shows the new value, not the cached one.

// `columns_are_the_same_only_with_equal_names_and_origins`
assert!(d.same_columns(&same_names_and_origins));
assert!(!d.same_columns(&renamed));
assert!(!d.same_columns(&other_origin));
assert!(!d.same_columns(&one_more_column));
```

  `shown` collects `raw(row, 0)` in display order. Set the sort by assigning `d.sort` and calling `resort()`; the test module can reach both.

- [ ] **Step 6:** Run `cargo test -p saveslot-app grid::result`. Expected: does not compile.
- [ ] **Step 7:** Implement. `replace_rows` replaces `rs`, `classes` and `categories`, clears `ready`, calls `resort()`, and leaves `sort`, `filters`, `edit` and `copy_only` alone. `same_columns` compares count, names and origins only, because an engine may derive a type name from the values.
- [ ] **Step 8:** Run the same command. Expected: pass.

---

### Task 2: Load more rows of a result

**Files:**
- Create: `crates/saveslot-app/src/query_tab/load_more.rs`, `crates/saveslot-app/src/load_more_ui_tests.rs`
- Modify: `query_tab.rs` (`ResultBody::Rows`, `start_run`, `on_result`, `finish_run`), `query_tab/result_edit.rs` (`apply_result_changes`), `main.rs`, `locales/en-US.ftl`

**Interfaces:**
- Consumes: Task 1.
- Produces:
  - `ResultBody::Rows { rerun_in: Option<String>, .. }`: the database its statement may run in again; `None` when it may not.
  - `QueryTab { loading_more: Option<EntityId>, .. }`: the grid being loaded; cleared in `finish_run`.
  - `pub enum LoadMore { Complete, Ready { step: usize, limit: usize }, Loading, Blocked(String), AtMaximum, RunAgain }`
  - `QueryTab::load_more_state(&self, ix: usize, cx: &App) -> LoadMore`
  - `QueryTab::load_more(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>)`

- [ ] **Step 1: Add the strings**

```ftl
action-load-more = Load more rows
query-load-more-pending = Apply or discard your changes before you load more rows.
query-load-more-running = Wait for the run to finish, then load more rows.
query-load-more-database = This result is from “{ $database }”. Switch the console to it to load more rows.
query-load-more-failed = Could not load more rows: { $error }
query-load-more-cancelled = Loading more rows was cancelled. The rows you had are still shown.
query-load-more-edited = The new rows were not used, because you changed the result while they loaded.
query-load-more-columns = The query now returns different columns. Run it again to see them.
```

- [ ] **Step 2: Write the failing UI tests.** They run on SQLite, which is always available. Move `connect_sqlite` from `result_edit_ui_tests.rs` to `ui_tests.rs` as `pub(crate)` and use it in both. Set `q.max_rows = 1_000`. `NUMBERS` is:

```sql
with recursive n(i) as (select 1 union all select i + 1 from n where i < 2500) select i from n
```

| Test | Asserts |
|---|---|
| `loading_more_grows_the_result_until_every_row_is_there` | `Ready { step: 1000, limit: 2000 }`; after one load 2,000 rows and title `Result 1 (2000 rows, truncated)`; after two, 2,500 rows, title `Result 1 (2500 rows)`, state `Complete`; still one result |
| `loading_more_keeps_a_name_the_user_gave` | after `rename_result(0, "mine", …)` and a load, the title is `mine` |
| `loading_more_updates_the_other_views` | with Transposed shown, `active_alt` has 2,000 rows after a load and is still Transposed |
| `rows_with_unapplied_edits_do_not_load_more` | on an editable table result with one pending cell, `Blocked(t!("query-load-more-pending"))`; calling `load_more` anyway leaves `is_running()` false |
| `an_edit_made_while_rows_load_is_kept` | start a load, set a cell before it ends; afterwards 1,000 rows, one pending change, and Output has `query-load-more-edited` |
| `a_failed_load_keeps_the_rows` | drop the table from another console, load; 1,000 rows remain, state `Ready`, Output has the failure |
| `changed_columns_keep_the_old_rows` | `alter table … add column` from another console, load `select *`; 1,000 rows, old columns, Output has `query-load-more-columns` |
| `closing_a_result_while_it_loads_leaves_the_others_alone` | two results, close the loading one; the other is unchanged and the run finishes |
| `a_result_of_another_database_is_not_loaded_from_this_one` | set `rerun_in` to `Some("other")` through a `_for_test` accessor; state is `Blocked` naming `other` |
| `statements_with_parameters_and_dry_runs_are_not_run_again` | state `RunAgain` for both |
| `a_statement_that_writes_is_never_run_again` | `insert … returning` of 1,500 rows gives `RunAgain`; the table still has 1,500 rows |
| `at_the_maximum_only_export_is_left` | `max_rows = 100_000`, `NUMBERS` up to 100,001: state `AtMaximum` |
| `applying_an_edit_keeps_the_rows_loaded_so_far` | load to 2,000, edit and apply; 2,000 rows |
| `loading_more_works_on_both_servers` | `select generate_series(1, 2500)` on PG and CRDB when set: 1,000 → 2,000 → 2,500 |
| `cancelling_a_load_keeps_the_rows` | on PG when set: a query whose rows past 1,000 are slow (`select i, case when i > 1000 then pg_sleep(0.05) end from generate_series(1, 5000) i`); cancel, then 1,000 rows and Output has `query-load-more-cancelled` |

  Tables are named `phase21_load_more_<test>` and dropped at the end.

- [ ] **Step 3:** Run `cargo test -p saveslot-app load_more`. Expected: does not compile.
- [ ] **Step 4: Fill `rerun_in` in `on_result`.** It is `Some(self.database.clone())` when `classify_statement(&sql) == StatementClass::Read` (the `saveslot-core` one), the statement had no binds, and the run is not a dry run. `on_result` gains a `bound: bool` parameter; `start_run` passes `!binds.is_empty()`, read before `binds` moves.
- [ ] **Step 5: Implement `load_more_state`.** First match wins:
  1. not truncated → `Complete`
  2. `loading_more` is this grid → `Loading`
  3. `rerun_in` is `None` → `RunAgain`
  4. `next_row_limit(rows, self.max_rows)` is `None` → `AtMaximum`
  5. `rerun_in` differs from `self.database` → `Blocked` (database)
  6. pending edits → `Blocked` (pending)
  7. `run` or `edit_apply_task` is set, or there is no session → `Blocked` (running)
  8. otherwise `Ready { step: limit - rows, limit }`
- [ ] **Step 6: Implement `load_more`.** Return unless `Ready`. Set `loading_more` and `run` (`total: 1, current: 1`); start the same 100 ms repaint task as `start_run` (extract it as `start_tick`). Tag the action with `action-load-more` and keep the tag in `check_action`, as `start_run` does. If the run is not already cancelling, `execute` the result's `sql` with `max_rows: Some(limit)`, never sending a `BEGIN`. Then handle the outcome and call `finish_run(None, …)`.
- [ ] **Step 7: Handle the outcome**, finding the result by its grid entity, as `on_edit_checked` does. Record history and an Output line in every case, and count the statement in `tx_statements` when a transaction is open.
  - Result gone: nothing more.
  - `57014`, or the run was cancelling: log `query-load-more-cancelled`.
  - Any other error, or an outcome without rows: log and notify `query-load-more-failed`.
  - Pending edits now: log and notify `query-load-more-edited`.
  - Not `same_columns`: log and notify `query-load-more-columns`.
  - Otherwise: `replace_rows`, then `cx.notify()` on the table. Do not call `TableState::refresh`: it rebuilds the columns. Update `rows`, `truncated`, `elapsed` and `mappable`; pass the rows to `chart` and `geo` as `replace_result_rows` does; rebuild `alt` in its current view if it belongs to this grid; clear `selected_cell` if it is in this result.
  - Title: replace the generated suffix only when the title still ends with it. Extract `fn rows_suffix(rows: usize, truncated: bool) -> String` from `on_result` and use it in both places.
- [ ] **Step 8:** In `apply_result_changes`, re-run with `self.max_rows.max(rows)`, where `rows` is the result's loaded count, read together with `sql`.
- [ ] **Step 9:** Run `cargo test -p saveslot-app load_more` and `cargo test -p saveslot-app result_edit`, three times each, with the PostgreSQL and CockroachDB variables set. Expected: pass. Report any test that skipped itself.

---

### Task 3: Footer, docs and ADR

**Files:**
- Modify: `query_tab.rs` (footer), `query_tab/load_more.rs`, `locales/en-US.ftl`, `docs/user/sql-editor.md`, `docs/user/charts.md`, `docs/user/maps.md`, `docs/phases/v0.11/phase-21-carry-over-and-release.md`, `CLAUDE.md`, `CHANGELOG.md`
- Create: `docs/decisions/ADR-108-load-more-results.md`
- Test: `load_more_ui_tests.rs`

**Interfaces:**
- Consumes: `LoadMore`, `load_more_state`, `load_more`, and the existing `export_result(ix, window, cx)`.
- Produces:
  - `struct MoreFooter { text: String, warn: bool, load: Option<(String, Option<String>)>, export: bool }`: `load` is the button's label and, when it is disabled, why.
  - `fn more_footer(state: &LoadMore, step: usize) -> Option<MoreFooter>`: pure; `step` labels a blocked button.
  - `QueryTab::render_more_rows(&self, ix: usize, cx: &mut Context<Self>) -> Option<AnyElement>`, which replaces the `truncated.then(…)` child of the footer.

- [ ] **Step 1: Strings.** `query-truncated` keeps its text and is shown for `RunAgain` only. Add:

```ftl
query-more-rows = More rows exist
query-load-more = Load { $shown } more
query-load-more-tip = Runs this query again and fetches more rows
query-loading-more = Loading more rows…
query-export-all = Export all…
query-at-maximum = More rows exist: export the result to get them all
```

- [ ] **Step 2: Write the failing test** `the_footer_offers_what_can_be_done` on `more_footer`, one assertion per row of the table in Step 4: `Complete` gives `None`; `Ready` with step 1,000 gives the label `Load 1,000 more`, enabled, and export; `Blocked("why")` gives the same label with `Some("why")`; `Loading` and `RunAgain` give text only; `AtMaximum` gives export without a load button.
- [ ] **Step 3:** Run `cargo test -p saveslot-app the_footer_offers`. Expected: fail.
- [ ] **Step 4: Implement `more_footer`, and `render_more_rows` on top of it.**

| State | Footer |
|---|---|
| `Complete` | nothing |
| `Ready` | warning icon, `query-more-rows`, button `load-more` (step through `group_digits`, tooltip `query-load-more-tip`), button `export-all` |
| `Blocked(why)` | the same, with `load-more` disabled and `why` as its tooltip |
| `Loading` | `query-loading-more` |
| `AtMaximum` | warning icon, `query-at-maximum`, button `export-all` |
| `RunAgain` | warning icon, `query-truncated` |

  Buttons are `.xsmall().outline()` with `ui::label_font`, like the others in the console.

- [ ] **Step 5:** Run `cargo test -p saveslot-app load_more`. Expected: pass.
- [ ] **Step 6: Docs.** ADR-108 records the chosen approach, the two rejected ones and the limits from the spec; set the next free number in `CLAUDE.md` to ADR-109. In `sql-editor.md`, describe **Load more** under *Results* and mention it where sorting a cut-off result is explained; `charts.md` and `maps.md` say that loading more rows updates them. Add a checked-off line to phase 21 under a new heading "Load more rows of a result". Under `### Added` in the changelog:

```markdown
- **Load more** rows of a query result that was cut off, in place: your sort, filters and column widths stay.
```

- [ ] **Step 7:** Run the full checks from Global Constraints.
- [ ] **Step 8: Look at it in the app** with a 5,000-row table: widen a column, sort, scroll down, load more. Widths, sort and scroll position must stay; check the footer in a narrow window and in both themes. Say so if this was not done.
