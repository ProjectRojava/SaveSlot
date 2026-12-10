# Phase 11e: `saveslot-lang` semantic core

| | |
|---|---|
| **Parent** | [Phase 11](phase-11-language-engine.md) §11.3 |
| **Depends on** | 11c, 11d; Phase 10 object model |
| **Unblocks** | 11f (classification), 11g, 11h, 11j |
| **Size** | L |

## Goal

Resolve names in a parsed script against the object model, with basic typing and statement classification. Pure and snapshot-tested; no UI.

## Work

- [x] New crate `saveslot-lang` (→ `saveslot-sql`, `saveslot-model`, `saveslot-core`).
- [x] `Analysis::new(text, dialect, Arc<ModelSnapshot>, FileContext { search_path, default_database })`; analysis is per statement, so edits re-analyse only the affected statement.
- [x] Script pre-pass: `SET search_path`, earlier `CREATE [TEMP] TABLE` as *local* objects, `\set` variables.
- [x] Scopes: per query block; CTE scope visible to later CTEs and the main query; `LATERAL` visibility; correlated subqueries see outer scopes; derived-table and CTE column lists (explicit or inferred); `USING`/`NATURAL` merged columns; recursive CTEs.
- [x] Resolution to `Resolved::{Object, Column, CteColumn, Alias, Local, Unknown, Ambiguous(Vec<…>)}`, honouring dialect case folding, quoting and `search_path` order.
- [x] Basic types: model column types, literals, casts, function return types via the routine catalog with arity/category overload resolution, operators on known types. Unknown stays `Unknown`, never an error.
- [x] **Statement classification:** `Read | Write { bounded } | Ddl | Transaction | Session | Unknown`; `Unknown` counts as write. `bounded` is false for no `WHERE` or a constant-true `WHERE`. Expose target relations for DML/DDL.
- [x] Test fixture: a model snapshot builder and a 10k-table generator reusable by 11g and 11m.

## Tests

- Resolution snapshots: correlated subqueries, `LATERAL`, recursive CTE, `USING`, shadowing, quoted vs unquoted, `search_path` order.
- Classification table test including `DELETE FROM t`, `DELETE … WHERE true`, `WITH … DELETE`, `SELECT … FOR UPDATE`, `EXPLAIN ANALYZE <write>`, `SELECT f()` (function calls stay `Read`; note the limitation in docs).
- Property test: analysis never panics on arbitrary text.

## Acceptance

1. Snapshot suite green for all scoping edge cases.
2. Classification matches the table; `Unknown` is treated as write.
3. Analysis of a 200-line statement against the 10k-table fixture is measured and recorded (gate set in 11m).

## Implementation notes

Decisions are in [ADR-025](../../decisions/ADR-025-semantic-analysis.md). The crate is `saveslot-lang`; `fixtures` (feature `testing`) has `ModelBuilder`, a `shop` model and the 10k-table `large` model.

Differences from the plan:

- `ModelSnapshot` is defined here (the model crate has no such type): an `Arc<DatabaseModel>`, its `ModelIndex` and the engine.
- `Resolved` gained `NotFound` (diagnosable absence) and `Cte` (a CTE used as a table); `Ambiguous` holds `Resolved` candidates.
- Analysis is per script, not per statement: the pass is a loop with script state, and the cost is small (below). Incremental re-analysis of one statement is left to 11k if it ever shows up in profiles.
- `Analysis` also answers editor questions for 11g/11h: `reference_at`, `sources_at` and `ctes_at` (what a name at the caret can mean), `type_of`, `statement_at`, `variables`.

Measured (release build, includes parsing): a 202-line statement joining 100 tables of the 10k-table model is analysed in about 1.2 ms. Building the snapshot (index over 10k tables) is a one-off at load time. The gate is set in 11m.

Known gaps are listed in the ADR. Classification does not look inside function bodies (`SELECT f()` is a read).
