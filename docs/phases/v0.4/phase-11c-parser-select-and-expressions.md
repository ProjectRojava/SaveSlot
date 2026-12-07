# Phase 11c: Parser: queries and expressions

| | |
|---|---|
| **Parent** | [Phase 11](phase-11-language-engine.md) §11.2 (part) |
| **Depends on** | 11b |
| **Unblocks** | 11d (shares expression parser), 11e, 11g, 11i |
| **Size** | L |

## Goal

Full-fidelity parsing of `SELECT` and the expression grammar for PostgreSQL and CockroachDB, with good recovery for half-typed queries, since this is what the editor sees most.

## Work

- [ ] **Expressions** with PG precedence: casts (`::`, `CAST`), `CASE`, `ARRAY[]`, row constructors, subscripts and slices, field selection, `IS [NOT] DISTINCT FROM`, `BETWEEN [SYMMETRIC]`, `ANY/ALL/SOME`, `EXISTS`, `COLLATE`, `AT TIME ZONE`, function calls (named args, `FILTER`, `WITHIN GROUP`, `VARIADIC`, `OVER`), custom operators, `OPERATOR(schema.op)`.
- [ ] **SELECT:** CTEs (`RECURSIVE`, `MATERIALIZED`), `DISTINCT ON`, select list with aliases and `*`/`t.*`, joins of all kinds incl. `LATERAL`, `USING`, `NATURAL`, derived tables with column lists, set operations, `GROUP BY` (`ROLLUP`, `CUBE`, `GROUPING SETS`), `HAVING`, `WINDOW` and frames, `ORDER BY … NULLS`, `LIMIT/OFFSET/FETCH`, `FOR UPDATE/SHARE`, `VALUES`, `TABLE x`.
- [ ] CRDB additions that live in queries: `AS OF SYSTEM TIME`, `@index` hints.
- [ ] **Recovery for editing states:** `SELECT u. FROM users u`, `SELECT FROM`, `WHERE` with no expression, unclosed `(` at EOF (missing-token insertion), trailing comma. Each yields one precise error plus a usable tree.
- [ ] Error messages carry expected-token hints (feeds 11h diagnostics).
- [ ] Hand-written typed AST accessors (`ast::SelectStmt`, `SelectItem`, `TableRef`, `JoinClause`, `Cte`, `Expr`, `ColumnRef`, `FuncCall`, …) with a documented convention for adding more.

## Tests

- Per-feature unit tests; CST snapshot tests (`insta`-style or checked-in expected trees).
- `tests/recovery/*.sql` with expected trees for the cases above.
- Property test: parser never panics, tree text equals input.
- Precedence table test against PG documentation examples.

## Acceptance

1. Every construct above parses without `ERROR` nodes in its test fixtures.
2. `SELECT u. FROM users u` yields exactly one error and a tree where `u.` is a column-ref node.
3. Parse throughput is linear (quick sanity bench; real benchmarks land in 11m).

## Implementation notes

Added in 11c beyond the checklist: a nesting limit (96 levels) and a chain limit (2000 operators, joins or set operations in a row) so hostile input cannot overflow the stack, since the tree library walks and drops trees recursively. One error is reported per token, so a single mistake does not echo as the grammar unwinds.

Known gaps, deliberately left for later (each degrades to a reported error, never to a failed run):

- `SEARCH` / `CYCLE` clauses on recursive CTEs.
- The right-nested join form `a JOIN b JOIN c ON … ON …`.
- `AT LOCAL`, `XMLELEMENT`-style keyword functions, `SETOF` / `%TYPE` in type names.
- `INSERT`, `UPDATE`, `DELETE` and `MERGE` (11d): a `WITH` in front of them makes the whole statement an `OPAQUE_STMT`.
- Dialect-specific query syntax for SQLite (`INDEXED BY`, `LIMIT a, b`); only PostgreSQL and CockroachDB are covered.
