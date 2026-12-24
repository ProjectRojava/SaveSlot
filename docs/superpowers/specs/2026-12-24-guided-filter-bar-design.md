# A filter bar that shows how to write a filter

Issue: [#17](https://github.com/ProjectRojava/SaveSlot/issues/17). Small change.

## Intent

The table filter bar already takes any `WHERE` expression, completes column names, underlines
problems and shows the server's error. It does not show a user *how* to write a filter. Fill those
gaps. (Assumption: this is for people who know roughly what they want but not the exact syntax. The
issue does not say.)

## Behaviour

### Operators are suggested

- After a column name and a space, the menu lists the operators that suit the column, each with a
  short explanation (`>=` "at least", `LIKE` "matches a pattern; % is any text").

  | Column | Operators, in this order |
  |---|---|
  | Most types | `=` `!=` `>` `<` `>=` `<=` `IN` `NOT IN` `BETWEEN` `IS NULL` `IS NOT NULL` |
  | Text | `=` `!=` `LIKE` `NOT LIKE`, `ILIKE` where the engine has it, then the rest as above |
  | JSON | `IS NULL` `IS NOT NULL` |

- Typing narrows the list: `>` leaves `>` and `>=`; `li` leaves `LIKE`.
- Choosing one adds a space, ready for the value. `IN` and `NOT IN` add ` (`.
- The menu opens only where an operator can go. After a finished condition (`id = 101 `) or a
  column used as the value (`a = b `) it stays closed, so Enter applies the filter.
- A boolean column is a complete filter by itself (`active`), so its menu waits for the first typed
  character.
- The list of allowed values (enums, `CHECK … IN`) after an operator works as today and comes first.
- `GROUP BY`, `HAVING`, `ORDER BY`, `LIMIT` and `RETURNING` are no longer suggested in the filter
  bar: they can never work there.

### The placeholder is a real example

`Example: id = 101  (Enter to apply, Esc to revert)`, using a column of the open table: the first
integer column, otherwise the first text column (`name = 'abc'`), otherwise the first column with
`IS NOT NULL`. The name is quoted when the engine needs it. Until the columns are known, the bar
shows the current text.

### Two errors say what to do

| Typed | Today | New |
|---|---|---|
| `userId = 101` (PostgreSQL, CockroachDB; the column is `userId`) | Column userId does not exist in t. | Write this column in double quotes: "userId". |
| `name = bob` or `name = "bob"` | Column bob does not exist in t. | There is no column bob. For text, use single quotes: 'bob'. |

- The second applies only to an unknown name used as a value: after a comparison, `LIKE` or in an
  `IN` list.
- Today a problem that ends at the caret is hidden, because the word may be unfinished. Once the
  filter is applied it is shown, next to the server's error.
- Hints never block applying a filter. The server has the last word.

### A clear button

- A × at the right end of the bar, shown while the bar has text or a typed filter is applied.
- It empties the bar and shows the unfiltered rows, then puts the caret back in the bar. If the text
  was never applied, nothing reloads.
- With pending changes it asks first, like applying a filter does. The "No rows match" screen's
  **Clear filter** button uses the same path, so it asks too (today it does not).
- Value-filter chips and the sort stay; chips keep their own × buttons.

## Non-goals

- A column / operator / value picker, and any change to Quick filter or Filter by value.
- Changing what the user typed (no automatic quoting).
- Operator suggestions or new messages in the SQL editor, the ORDER BY bar or query results.

## Approaches

| Approach | Trade-off |
|---|---|
| **Guided SQL bar (chosen)** | Smallest change; keeps `AND`/`OR`, functions and recent filters. Users still see SQL |
| Condition picker instead of the bar | No SQL needed, values quoted for the user; loses `OR` and functions, overlaps Quick filter |
| Bar plus a picker that writes into it | Suits both kinds of user; most work and a second way to do the same thing |

The owner chose the guided SQL bar.

## Left to the builder

- Suggestions, messages and the example are decided in `saveslot-lang` next to `FilterContext`, and
  unit tested there; the app only wires them (`data_tab/filter_editor.rs`, `data_tab.rs`).
- Operators per engine come from the dialect or `Capabilities`, never from `EngineKind` in the UI.
- Tests: unit tests for each engine's quoting and for where the menu stays closed; UI tests that a
  chosen operator lands in the bar, that Enter after `id = 101 ` applies, and that clearing asks
  when there are pending changes.
- Update `docs/user/data-viewer.md` and `CHANGELOG.md`. No ADR: ADR-037 and ADR-039 still hold.
- Look at the bar in a real window, light and dark, before calling it done.
