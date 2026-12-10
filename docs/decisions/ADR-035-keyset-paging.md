# ADR-035: Table pages are fetched by key, with OFFSET only for far jumps

- **Status:** Accepted (Phase 12a). Refines ADR-007 (data grid paging) and keeps ADR-008 (no server-side cursors).

## Context

Table tabs page with `LIMIT $1 OFFSET $2` over an `ORDER BY` of the user's sort or the primary key (`saveslot_core::page::build_page_query`). The server still reads and discards every skipped row, so page *k* costs O(k × page size): scrolling to the end of a 50M-row table takes seconds per page, and Phase 12's criterion 1 asks for < 300 ms at any depth. Rows inserted or deleted ahead of the viewport also shift OFFSET pages, so a walk can skip or repeat rows.

Keyset ("seek") paging asks for rows *after the last key seen*, which an index answers in O(page size) at any depth. It needs a total order (a unique key at the end of the sort), the previous page's key values, and care with NULLs and mixed directions. Checked on PG 18, CockroachDB v26.4 and SQLite 3.46 (the system library; the bundled one is 3.54): all three support row-value comparison (`(a, b) > ($1, $2)`) and `NULLS FIRST/LAST`; their defaults differ (PostgreSQL sorts NULLs **last** ascending; CockroachDB and SQLite sort them **first**).

## Decision

1. **Keyset applies when the relation has a row identity** (`RowIdentity`, ADR-009, including CockroachDB's hidden `rowid`). The identity columns are appended to the user's sort as tiebreakers (ascending, after any user columns not already in it), which makes the order total. Relations without an identity (views, keyless SQLite `WITHOUT ROWID` cases, foreign tables without a key) keep OFFSET paging unchanged.
2. **Builder in `saveslot-core::page`** (pure, snapshot-tested per dialect): `build_keyset_query(dialect, request, cursor)` where the cursor is `Start`, `After(key values)`, `Before(key values)` or `End`. Key values are the previous page's boundary row as **text** (ADR-003) and are bound as `$n::text::<column type>` with the column's declared type; the comparison is on the real column (`"_t"."k"`), never on its `::text` output, so ordering and collation are the server's.
3. **Predicate shape.** When every sort key has the same direction and none is nullable, the builder emits a row comparison `("_t"."a", "_t"."b") > ($1, $2)` (index-friendly on all three engines). Otherwise it emits the expanded form `a > $1 OR (a = $1 AND (b > $2 OR …))`, with each nullable key's step split into `IS NULL` / `IS NOT NULL` branches placed according to where NULLs sort for that direction.
4. **NULL placement follows the engine's default**, reported by `Dialect` (`nulls_first_when_ascending`): PG false, CockroachDB and SQLite true. The builder does not add `NULLS FIRST/LAST` to the `ORDER BY`, so the server can still use a plain index; the predicate is written to match the default order instead.
5. **Backward and end.** Previous pages use `Before(key)` with every direction reversed, then the fetched rows are reversed in memory. "Jump to end" is `End`: the reversed order with no predicate. Each page fetches `n + 1` rows to know whether another page exists (ADR-007's bounded-read rule).
6. **Random access.** The grid keeps a sparse map of page index → boundary keys. Scrolling to an adjacent page seeks from a known boundary. A far scrollbar jump (more than a few pages from any known boundary) runs **one** OFFSET query with the same total order to land there, shows placeholders meanwhile, marks the position as approximate with a subtle indicator, and continues by key from that page's boundaries. Row positions shown to the user are estimates while rows change underneath; the rows themselves are never skipped or repeated within a key walk.
7. **Filters compose**: the user filter stays `WHERE (<filter>)`, and the key predicate is `AND`ed after it in its own parentheses.

## Consequences

- Deep pages cost the same as the first on indexed keys. A user sort on an unindexed column still sorts the whole table per page; keyset only removes the OFFSET skip cost there.
- The grid has to carry per-page boundary keys and an "approximate position" state; `paging.rs` window math stays as is.
- The keyset query needs each key column's type for the parameter cast; it comes from `TableDescription`, which every table tab already has.
- Query results in the SQL editor are unaffected (they stay bounded reads of the statement, ADR-008).
