# ADR-022: Parser architecture

- **Status:** Accepted. Phase 11a; implemented in 11b–11d.

## Context
The editor needs a syntax tree that works on text that is half typed, never loses a byte (formatter, folding, selection by
node), and covers PostgreSQL, CockroachDB and SQLite. A full grammar for every statement is a long tail; execution must
never depend on it.

## Decision
- **New crate `saveslot-sql`** with no workspace dependencies, `unsafe` forbidden. It owns the lexer, the parser and the typed
  AST. The v0.1 lexer and splitter in `saveslot-core` move here and are deleted from core in 11b.
- **Hand-written recursive descent** that emits `Start / Token / Finish / Error` events; a separate step builds the tree
  (the rust-analyzer design). Trivia (whitespace, comments) is attached by the builder, not the grammar.
- **`rowan` 0.16.1 (pinned `=0.16.1`)**, MIT OR Apache-2.0, for the lossless tree. The 0.18 alpha is not used. If rowan ever blocks
  us, the event stream is the stable interface and the tree can be replaced.
- **One `SyntaxKind` enum for all dialects.** Dialect differences are feature flags on a `Dialect` value plus keyword tables
  (reserved / unreserved per dialect); they are not separate grammars.
- **Opaque fallback.** Every statement becomes a known node or `OPAQUE_STMT` (kept lossless, range exact). Unknown or
  unsupported syntax degrades editor features, never execution.
- **Recovery rules.** Synchronise on `;` and clause keywords; insert missing `)` and identifiers at EOF; an `ERROR` node never
  swallows the next statement. Each error carries expected-token hints.
- **Typed AST** is a hand-written layer of newtype accessors over `SyntaxNode`, added per construct.
- Statement ranges come from the parser (`statements`, `statement_at`), replacing the splitter; its tests are kept.

## Consequences
- The tree is a pure function of text and dialect, so it is fuzzed (no panic, tree text equals input) and corpus-tested.
- `rowan` is a new dependency of one crate that has no I/O.
- Phase 16 adds MySQL/MariaDB by adding a dialect, not a parser.

## Amendment (Phase 11d): structured head, loose tail
Statements with a large option grammar (`CREATE`, `ALTER`, `DROP`, `TRUNCATE`, `COMMENT ON`, `GRANT`,
transaction and session statements, `BACKUP`/`RESTORE`, `PRAGMA`, `ATTACH`) are parsed as a *structured
head and a loose tail*. The head records what the analysis and the guard rails need: the statement node
kind, the object-kind words, one `TARGET_REF` per name the statement acts on, and `COLUMN_DEF` nodes for
`CREATE TABLE`. The tail is kept losslessly with its parentheses checked, so an option we do not model
is never a false error and never changes where the statement ends.

- `TARGET_REF` is the contract for "what does this statement touch": the table of an `INSERT`/`UPDATE`/
  `DELETE`/`MERGE`, every name of a `DROP`, both the index and the table of `CREATE INDEX`. Tables a
  query or `FROM`/`USING` only reads are not targets. 11e's classification and 11f's model invalidation
  read it through `ast::Statement::targets`.
- `INSERT`, `UPDATE`, `DELETE` and `MERGE` have a full grammar, also as data-modifying CTEs.
- Dialect statements (`UPSERT`, `BACKUP`, `RESTORE` for CockroachDB; `PRAGMA`, `ATTACH`, `REPLACE INTO`,
  `INSERT OR …` for SQLite) are recognised only in their dialect and are `OPAQUE_STMT` elsewhere.
- SQLite quoting (`` `x` ``, `[x]`) and the `GLOB`/`REGEXP`/`MATCH` operators are lexer/grammar flags of
  the SQLite dialect.
