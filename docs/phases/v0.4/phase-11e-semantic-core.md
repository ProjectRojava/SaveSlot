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

- [ ] New crate `saveslot-lang` (→ `saveslot-sql`, `saveslot-model`, `saveslot-core`).
- [ ] `Analysis::new(text, dialect, Arc<ModelSnapshot>, FileContext { search_path, default_database })`; analysis is per statement, so edits re-analyse only the affected statement.
- [ ] Script pre-pass: `SET search_path`, earlier `CREATE [TEMP] TABLE` as *local* objects, `\set` variables.
- [ ] Scopes: per query block; CTE scope visible to later CTEs and the main query; `LATERAL` visibility; correlated subqueries see outer scopes; derived-table and CTE column lists (explicit or inferred); `USING`/`NATURAL` merged columns; recursive CTEs.
- [ ] Resolution to `Resolved::{Object, Column, CteColumn, Alias, Local, Unknown, Ambiguous(Vec<…>)}`, honouring dialect case folding, quoting and `search_path` order.
- [ ] Basic types: model column types, literals, casts, function return types via the routine catalog with arity/category overload resolution, operators on known types. Unknown stays `Unknown`, never an error.
- [ ] **Statement classification:** `Read | Write { bounded } | Ddl | Transaction | Session | Unknown`; `Unknown` counts as write. `bounded` is false for no `WHERE` or a constant-true `WHERE`. Expose target relations for DML/DDL.
- [ ] Test fixture: a model snapshot builder and a 10k-table generator reusable by 11g and 11m.

## Tests

- Resolution snapshots: correlated subqueries, `LATERAL`, recursive CTE, `USING`, shadowing, quoted vs unquoted, `search_path` order.
- Classification table test including `DELETE FROM t`, `DELETE … WHERE true`, `WITH … DELETE`, `SELECT … FOR UPDATE`, `EXPLAIN ANALYZE <write>`, `SELECT f()` (function calls stay `Read`; note the limitation in docs).
- Property test: analysis never panics on arbitrary text.

## Acceptance

1. Snapshot suite green for all scoping edge cases.
2. Classification matches the table; `Unknown` is treated as write.
3. Analysis of a 200-line statement against the 10k-table fixture is measured and recorded (gate set in 11m).
