# ADR-025: Semantic analysis: resolution outcomes and statement classes

- **Status:** Accepted. Phase 11e (`saveslot-lang`).

## Context
Completion, diagnostics, guard rails and query parameters all ask the same questions of a script: what does this name refer
to, what type is this expression, what does this statement do to the database. The model the answers come from is partial:
schemas load lazily (Phase 10), the catalogs hold hundreds of built-in functions the model does not list, and scripts
create objects the model has never seen. A wrong "this name does not exist" is worse than silence.

## Decision
- **Two kinds of "no".** `Resolved::Unknown` means the model cannot tell (an empty snapshot, a schema or table whose
  columns are not loaded, a function with no match, a script-created table after an `ALTER`). `Resolved::NotFound` means
  every source that could hold the name is complete and none does. Only `NotFound` may become a diagnostic. Unqualified
  names that match no column in any complete scope are `NotFound`; names behind a source with unloaded columns are `Unknown`.
- **Functions never resolve to `NotFound`.** An unmatched function is `Unknown`; overloads that still fit after arity and
  type filtering are `Ambiguous` only when every argument type is known, and an exact type match breaks the tie.
- **Names compare as the engine compares them.** PostgreSQL and CockroachDB: an unquoted name folds to lower case and
  matches the catalog name exactly; a quoted name matches exactly. SQLite compares everything case-insensitively. The model
  index folds both sides, so its hits are filtered again with these rules.
- **Script state flows forward.** `SET search_path`, `RESET`, `CREATE [TEMP] TABLE|VIEW` (also `AS SELECT`), `DROP` and
  psql `\set` change what later statements see; nothing flows backwards. `SET LOCAL` is treated like `SET` (transaction
  boundaries are not tracked). A local table is unreliable after an `ALTER` and says so (`complete = false`).
- **Recursive CTEs are analysed twice.** The anchor term decides the columns, so the body is analysed once to learn them
  (scopes and references of that pass are discarded), then again with the CTE in scope, so each name is recorded once.
- **Statement classes.** `Read`, `Write { bounded }`, `Ddl`, `Transaction`, `Session`, `Unknown`, decided from the tree and
  nothing else. `Unknown` counts as a write.
  - `bounded` is false when an `UPDATE` or `DELETE` has no `WHERE`, or one that is constant true (`true`, `1 = 1`, `a = a`,
    `not false`, `x or true`; a bare number only on SQLite). `TRUNCATE` is `Write { bounded: false }`: it touches every row.
  - A query is as dangerous as the worst statement inside it: `WITH d AS (DELETE …) SELECT …` is a write and exposes the
    `DELETE`'s targets. `SELECT … INTO` is `Ddl`.
  - **Function calls are not analysed.** `SELECT f()` is a `Read` even when `f` writes. The server (read-only sessions,
    transaction rollback in dry runs) stays the first line of defence; ADR for the guard rails (11f) states the caveat.
  - `EXPLAIN ANALYZE` runs its statement: `Unknown`. `COPY`, `CALL`, `DO`, `EXECUTE` and unrecognised psql commands are
    `Unknown`. `PRAGMA` and `ATTACH` are `Session` (a state-changing pragma is not told apart).
- **Bounded work.** The walk follows left-nested chains (`a + b + …`, `UNION`s, joins) in loops and stops at 300 levels of
  other nesting, so a hostile script cannot overflow the stack; names beyond that depth stay unrecorded.
- **Types are categories, not engine types** (`Ty`): enough to rank completions and to type derived columns. Anything
  unrecognised is `Ty::Other(name)`; an unknown operand makes arithmetic `Unknown`.

## Consequences
- 11h reports unknown names only for `NotFound`, so an unloaded schema never produces a wall of squiggles.
- 11f can treat `Unknown` as a write without special cases, and gets the relations a statement touches from the analysis.
- Known gaps (each yields `Unknown`, never a false `NotFound`): composite field access, `MERGE` bodies, `RETURNING`
  columns of data-modifying CTEs, `SEARCH`/`CYCLE`, SQLite `INDEXED BY`, cross-database names, `search_path` set inside
  functions or by `ALTER ROLE`.
