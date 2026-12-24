# Guided filter bar Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The table filter bar shows users how to write a filter: operator suggestions, a real example, two clearer errors and a clear button.

**Architecture:** `saveslot-lang::FilterContext` already analyses the bar's text. It gains operator suggestions and better messages, in child modules of `filter`, plus a pure function for the example. `saveslot-app` only wires them into the existing bar (`data_tab/filter_editor.rs`, `data_tab.rs`).

**Tech Stack:** Rust 2024, GPUI Kit `=0.12.0`. No new dependencies.

**Spec:** `docs/superpowers/specs/2026-12-24-guided-filter-bar-design.md`

## Global Constraints

- Do not commit or push unless the owner asks (CLAUDE.md). This replaces the skills' commit steps.
- No Claude Fable model for any subagent (the owner's condition in the foreign-key links plan, carried over).
- Filter bar only: the SQL editor, the ORDER BY bar and query results keep their suggestions and messages.
- Never change what the user typed, and never block applying a filter.
- The UI never branches on `EngineKind`. `ILIKE` is decided from `SqlDialect` in `saveslot-lang`.
- UI strings go in `crates/saveslot-app/locales/en-US.ftl`, sentence case. No `unwrap`/`expect` on user data; slice `&str` only at token or char boundaries.
- `CHANGELOG.md` and `docs/user/data-viewer.md` land with the change. No ADR.

## Review Focus

- The caret is inside a finished filter (`id | = 5`): typing a space there must not open a menu whose Enter would insert a second operator. (Task 1)
- The explorer has not loaded the table's model: no operators and no false messages, but the example still shows. (Tasks 1, 3)
- An unquoted value that is more than one word (`email = bob@x.com`): no advice to quote only `bob`. (Task 2)
- Column names that need quoting (`order`, `First name`, MySQL backticks): quoted correctly in the example and the message. (Tasks 2, 3)
- A type whose name merely contains "int" (`point`, `int4range`): not given `= 101` as its example. (Task 3)

---

### Task 1: Operator suggestions

**Files:**
- Create: `crates/saveslot-lang/src/filter/operators.rs` (`mod operators;` in `filter.rs`)
- Create: `crates/saveslot-app/src/filter_bar_ui_tests.rs` (declare beside `data_ui_tests`)
- Modify: `crates/saveslot-lang/src/completion.rs` (`CompletionKind`), `crates/saveslot-lang/src/filter.rs`, `crates/saveslot-app/src/query_tab/language.rs` (`lsp_kind`), `crates/saveslot-app/src/data_tab/filter_editor.rs`

**Interfaces:**
- Produces: `CompletionKind::Operator` (label `"operator"`, `lsp::CompletionItemKind::OPERATOR`).
- Produces, on `FilterContext`: `fn operator_completions(&self, filter: &str, offset: usize) -> Option<Vec<CompletionItem>>`; `fn column(&self, name: &Ident) -> Option<&saveslot_model::Column>`, extracted from `allowed_values_of`, which then uses it.
- Produces, for later UI tests: `fn sqlite_table(cx: &mut TestAppContext, sql: &[&str], table: &str) -> (Connected, Entity<DataTab>, Table, tempfile::TempDir)`, taken from the setup in `the_filter_bar_offers_a_check_lists_values_on_sqlite`, model loaded and filter focused. Make `data_ui_tests::{frame, drawn}` `pub(crate)`.

**Where an operator goes.** Lex `filter[..offset]` with `saveslot_sql::tokenize_dialect`. Take the last column of this table (bare, quoted or `table.column`) that starts a condition: it is first in the text, or follows `AND`, `OR`, `NOT`, or a `(` that itself starts a condition. An `AND` that closes a `BETWEEN` does not count. `typed` is the text from the end of that column to the caret, without leading spaces. Offer the operators whose label starts with `typed`, ignoring case, and replace `typed`. This also covers `id not i` and `id is n`. Offer nothing when:

- `typed` is empty and there is no space after the column, or the column is boolean;
- the text after the caret, trimmed, is not empty and does not start with `)`, `AND` or `OR`.

**What is offered** (label: `detail`), in the spec's order per type (`Ty::from_type_name`):

`=` equal to · `!=` not equal to · `>` greater than · `<` less than · `>=` at least · `<=` at most · `LIKE` matches a pattern; % is any text · `NOT LIKE` does not match a pattern · `ILIKE` like LIKE, ignoring case · `IN` any of a list · `NOT IN` none of a list · `BETWEEN` between two values, both included · `IS NULL` has no value · `IS NOT NULL` has a value

For a boolean column with something typed, also `AND` (both must match) and `OR` (either may match). `insert_text` is the label plus a space, or plus ` (` for `IN`/`NOT IN`. Label and text are lower case when `typed` is a lower-case word, as keywords are today.

- [ ] **Step 1: Write the failing unit tests** in `operators.rs`. The table is `t(id integer, name text, active boolean, doc jsonb, "userId" integer)`; `ops(engine, text)` returns the labels of `Operator` items with the caret at the end, `ops_at` takes a caret.

```rust
#[test]
fn a_column_and_a_space_offer_the_operators_of_its_type() {
    assert_eq!(ops(Postgres, "id "), ["=", "!=", ">", "<", ">=", "<=", "IN", "NOT IN", "BETWEEN", "IS NULL", "IS NOT NULL"]);
    assert_eq!(ops(Postgres, "name ")[..5], ["=", "!=", "LIKE", "NOT LIKE", "ILIKE"]);
    assert!(!ops(Sqlite, "name ").contains(&"ILIKE".into()));
    assert!(!ops(MySql, "name ").contains(&"ILIKE".into()));
    assert_eq!(ops(Postgres, "doc "), ["IS NULL", "IS NOT NULL"]);
    for text in ["\"userId\" ", "t.id ", "id = 1 AND id ", "(id ", "NOT id "] {
        assert_eq!(ops(Postgres, text).len(), 11, "{text}");
    }
}

#[test]
fn typing_narrows_the_operators() {
    assert_eq!(ops(Postgres, "id >"), [">", ">="]);
    assert_eq!(ops(Postgres, "id>"), [">", ">="]);
    assert_eq!(ops(Postgres, "name li"), ["like"]);
    assert_eq!(ops(Postgres, "id not i"), ["not in"]);
    assert_eq!(ops(Postgres, "active a"), ["and"]);
}

#[test]
fn the_menu_stays_closed_where_no_operator_goes() {
    for text in ["", "id", "id = ", "id = 101 ", "id = id ", "id BETWEEN 1 AND id ", "lower(name ",
                 "id IN (id ", "name = 'id ", "active ", "nope "] {
        assert!(ops(Postgres, text).is_empty(), "{text}");
    }
    assert!(ops_at(Postgres, "id  = 5", 3).is_empty());
    assert_eq!(ops_at(Postgres, "(id )", 4).len(), 11);
    // Also: a context for a table the model does not have offers nothing for "id ".
}

#[test]
fn an_operator_brings_what_comes_before_the_value() {
    // insert_text and replace for: "id " + "=" → ("= ", 3..3); "id >" + ">=" → (">= ", 3..4);
    // "id " + "IN" → ("IN (", 3..3)
}

#[test]
fn words_that_cannot_work_in_a_filter_are_not_suggested() {
    // completions() for "lower(name) l", "… g", "… h", "… o", "… r": no label equals (ignoring case)
    // GROUP BY, HAVING, ORDER BY, LIMIT, RETURNING. The ORDER BY clause context still offers LIMIT.
}
```

- [ ] **Step 2: Run them, expect failure:** `cargo test -p saveslot-lang filter`
- [ ] **Step 3: Implement.** `FilterContext::completions` tries values (as today), then operators, then the general list without the five words, for `Clause::Where` only. In `filter_editor.rs`, let `Operator` items through the empty-`replace` filter, as `Value` is, and show only their `detail` without the kind. Leave the "add a space" rule to `Keyword`.
- [ ] **Step 4: Run again, expect PASS,** including the existing enum and check-list tests: `s =` still lists the values.
- [ ] **Step 5: Write the UI test** `choosing_an_operator_writes_it_and_enter_applies_a_finished_filter` on SQLite, with `phase12_ops(id INTEGER PRIMARY KEY, name TEXT)` holding ids 1 and 2:

```rust
// Type "id " one character at a time, then press Enter with the menu open.
assert_eq!(text(cx), "id = ");
assert!(recent(cx).is_empty()); // nothing was applied
// Type "2 " and press Enter: the menu is closed, so the filter applies.
wait_for(cx, "only row 2", |cx| val(cx, &table, 0, 0) == Some(Some("2".into())) && val(cx, &table, 1, 0).is_none());
```

- [ ] **Step 6: Run** `cargo test -p saveslot-app filter_bar` and the existing `the_filter_bar` tests. Expected: PASS.

---

### Task 2: Errors that say what to do

**Files:**
- Create: `crates/saveslot-lang/src/filter/hints.rs`
- Modify: `crates/saveslot-lang/src/filter.rs` (`diagnostics`), `crates/saveslot-app/src/data_tab.rs` (`bar_changed`, `set_filter`)
- Test: `hints.rs`, `filter_bar_ui_tests.rs`

**Interfaces:**
- Consumes: `FilterContext::column` and `sqlite_table` from Task 1.
- Produces: `fn hint(&self, filter: &str, unknown: &Range<usize>) -> Option<String>` on `FilterContext`. `diagnostics` uses it to replace the message of an `unknown-column`; code and range stay. `insight.rs` is not changed.

Rules, first match wins; otherwise the message stays as today:

1. The name is unquoted and a column differs from it only in case: `Write this column in double quotes: "userId".`, quoted with the snapshot dialect's `quote_ident`.
2. The name has no dot, is a whole value, and is in a value's place: `There is no column bob. For text, use single quotes: 'bob'.`, with the literal from the dialect's `literal`. A value's place is after a comparison, `LIKE` or `ILIKE`, or in an `IN (…)` list. A whole value is followed by the end, `)`, `,`, `AND` or `OR`.

- [ ] **Step 1: Write the failing unit tests**, on the Task 1 table:

```rust
#[test]
fn a_column_in_the_wrong_case_is_shown_in_quotes() {
    for engine in [Postgres, Cockroach] {
        assert_eq!(message(engine, "userId = 101"), "Write this column in double quotes: \"userId\".");
    }
    assert!(messages(Sqlite, "userId = 101").is_empty());
}

#[test]
fn text_without_quotes_is_told_to_use_them() {
    let hint = "There is no column bob. For text, use single quotes: 'bob'.";
    for text in ["name = bob", "name = \"bob\"", "name LIKE bob", "name IN ('a', bob)", "(name != bob) AND id = 1"] {
        assert_eq!(message(Postgres, text), hint, "{text}");
    }
    assert!(messages(MySql, "name = \"bob\"").is_empty()); // a string there
}

#[test]
fn other_unknown_names_keep_the_plain_message() {
    assert_eq!(message(Postgres, "bob = 1"), "Column bob does not exist in t.");
    assert!(!message(Postgres, "name = bob@x.com").contains("single quotes"));
}
```

- [ ] **Step 2: Run them, expect failure:** `cargo test -p saveslot-lang filter`
- [ ] **Step 3: Implement `hint`** and use it in `diagnostics`. Run again, expect PASS.
- [ ] **Step 4: Write the UI test** `applying_a_filter_shows_the_problem_at_its_end` on SQLite: type `name = bob` and assert there is no problem yet. Press Enter, wait for `delegate().error` to be set, then assert the bar's problem is the `'bob'` hint, the text is unchanged and the rows are still there. Type one more letter: the problem is hidden again.
- [ ] **Step 5: Implement.** `bar_changed` hides a problem that ends at the caret, except when the filter bar's trimmed text equals a non-empty `applied_filter`. `set_filter` calls `bar_changed(true, cx)` once `applied_filter` is set. The same rule must hold after Enter's line break is removed, which analyses the text again.
- [ ] **Step 6: Run** `cargo test -p saveslot-app filter_bar`. Expected: PASS.

---

### Task 3: The placeholder is an example from the table

**Files:**
- Create: `crates/saveslot-lang/src/filter/example.rs`
- Modify: `crates/saveslot-lang/src/completion.rs` (extract the quoting), `ty.rs`, `lib.rs` (re-export); `crates/saveslot-app/src/data_tab.rs` (`finish_init`), `locales/en-US.ftl`
- Test: `example.rs`, `filter_bar_ui_tests.rs`

**Interfaces:**
- Produces: `pub fn filter_example(dialect: SqlDialect, columns: &[saveslot_core::TableColumn]) -> Option<String>`
- Produces: `pub(crate) fn written_name(dialect: SqlDialect, name: &str, quoted: bool) -> String`, the body of the completer's `ident`, which then calls it.

- [ ] **Step 1: Write the failing unit test** `the_example_uses_a_column_of_the_table`:

| Dialect | Columns (`hidden` marked) | Example |
|---|---|---|
| Postgres | `name text`, `id integer` | `id = 101` |
| Postgres | `userId integer` | `"userId" = 101` |
| MySQL | `order int` | `` `order` = 101 `` |
| Postgres | `First name text` | `"First name" = 'abc'` |
| Postgres | `p point`, `r int4range`, `name text` | `name = 'abc'` |
| Postgres | `doc jsonb` | `doc IS NOT NULL` |
| CockroachDB | `rowid bigint` (hidden), `name text` | `name = 'abc'` |
| any | none | `None` |

- [ ] **Step 2: Run it, expect failure:** `cargo test -p saveslot-lang example`
- [ ] **Step 3: Implement.** In `Ty::from_type_name`, give `point` and names ending in `range` their own arm (`Ty::Other`) before the "contains int" rule. Run all of `cargo test -p saveslot-lang`, expect PASS.
- [ ] **Step 4: Write the UI test** `the_placeholder_is_an_example_from_the_table` on SQLite, reading `EditorState::placeholder()`: `Example: id = 101  (Enter to apply, Esc to revert)`. Open the table without loading the model first: the example does not need it.
- [ ] **Step 5: Implement.** Add `data-filter-placeholder = Example: { $example }  (Enter to apply, Esc to revert)`. `finish_init` calls `set_placeholder` with it, using the columns it already receives. Without an example, the current text stays.
- [ ] **Step 6: Run** `cargo test -p saveslot-app filter_bar`. Expected: PASS.

---

### Task 4: The clear button

**Files:**
- Modify: `crates/saveslot-app/src/data_tab.rs` (`clear_filter`, the bar in `render`)
- Test: `crates/saveslot-app/src/filter_bar_ui_tests.rs`

**Interfaces:**
- Consumes: `guard_pending(window, cx, Proceed)`, `set_filter`, `sqlite_table`.
- Produces: `clear_filter` keeps its signature; both the new × and the "No rows match" button call it. Test-only `clear_filter_for_test(&mut self, window, cx)`.

- [ ] **Step 1: Write the failing UI tests** on SQLite:
  - `clearing_shows_every_row_and_keeps_the_sort_and_chips`: with a sort, a value filter and `id = 2` applied, clearing empties the text and `delegate().filter`, leaves `order` and `value_filters` equal to before, and focuses the bar.
  - `clearing_text_that_was_never_applied_does_not_reload`: type `id = 2`, clear; the text is empty and `delegate().is_loading()` is false straight away.
  - `clearing_with_pending_changes_asks_first`: apply `id = 2`, change a cell with `set_input`, clear; `has_active_dialog` is true, and the text, filter and pending count are unchanged.
  - `the_clear_button_shows_only_when_there_is_something_to_clear`: find it with the existing `drawn` helper and a debug selector. Absent at first, present after typing, absent after clearing.
- [ ] **Step 2: Run them, expect failure:** `cargo test -p saveslot-app filter_bar`
- [ ] **Step 3: Implement.** With no applied filter, empty the bar and focus it. Otherwise do that and `set_filter(String::new(), cx)` inside `guard_pending`. Add an extra-small `ui::icon_button` with `IconName::Close` and the existing `data-clear-filter` text as the last child of the filter's `render_bar`, not the ORDER BY bar's. Show it when the text or `applied_filter` is not empty.
- [ ] **Step 4: Run again.** Expected: PASS.

---

### Task 5: Docs and full verification

**Files:**
- Modify: `docs/user/data-viewer.md` (Filter section), `CHANGELOG.md`

- [ ] **Step 1: User docs.** Describe the operator list, the example, the two messages and the × (it asks first when there are pending changes, and keeps the sort and chips). Correct the line saying completion offers "columns, functions and keywords".
- [ ] **Step 2: Changelog,** under Unreleased, linking issue 17. `Added`: the filter bar suggests operators, shows an example from your table and has a clear button. `Changed`: clearer messages for unquoted text and column names; **Clear filter** asks before discarding pending changes. `Internal`: extend the existing design line with the plan and tests.
- [ ] **Step 3: Verify:**

```bash
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
./scripts/check-deps.sh
cargo test --workspace
```

  Run the `saveslot-app` filter tests three times. Set the `SAVESLOT_TEST_*` variables for PostgreSQL, CockroachDB, MySQL and MariaDB first; if a server is not available, say which engines were skipped.
- [ ] **Step 4: Look at it in a real window,** light and dark: the example, the operator menu over the grid, both messages, the ×, and a narrow window. Report anything not checked.
