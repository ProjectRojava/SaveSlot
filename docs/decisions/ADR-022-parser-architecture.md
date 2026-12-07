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
