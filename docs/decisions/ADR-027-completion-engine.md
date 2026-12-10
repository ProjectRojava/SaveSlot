# ADR-027: Completion engine

Status: accepted (Phase 11g)

## Context

Completion runs on text the parser has only half understood (`SELECT u. FROM users u`, `JOIN c ON `). It runs on every keystroke, against models of up to 10k tables, and must stay under the 50 ms budget of the phase.

## Decisions

1. **The caret position is read from tokens, not from the tree.** `saveslot-lang::cursor` lexes the statement up to the caret and scans backwards: the nearest clause keyword at the current parenthesis level gives the clause, an unmatched `(` is classified (call, `INSERT` column list, `VALUES` row, grouping, subquery), and `a.b.` before the word is the qualifier. The lexer never fails and has no recovery heuristics to go wrong, whereas the error-recovered tree places missing pieces differently per grammar rule. The tree and scopes are still used for what they are good at: which names are visible (`Analysis::sources_at`, `ctes_at`).
2. **Scopes are looked up at the end of the last token before the caret, then at the caret.** A scope ends where the parser gave up, so a caret after `… AND ` lies outside the inner query's range and would see the outer query's names.
3. **After a complete operand only keywords are offered** (`FROM orders o |`, `SELECT a |`): a name there would be an alias or a syntax error. After `AS` and `::` nothing is offered.
4. **Order:** how the name matches the word (prefix before fuzzy), then scope locality (stars and join suggestions, the innermost query's columns, outer columns, functions, keywords), then type fit, then use in the local history, then the name. Keywords keep the list's order so the common ones come first.
5. **Join suggestions come from foreign keys only.** After `ON`: conditions between the new table and the others; after `JOIN`: whole clauses for tables on either end of a key of a table in the query. Incoming keys are found by scanning the model's tables (a string comparison per constraint). Without keys, plain table names are offered.
6. **Names outside the search path are offered qualified and only once something is typed**, so an empty prefix never lists 10k tables. System schemas are left out the same way.
7. **Kinds travel as data.** The editor's menu ignores `CompletionItem::kind` (S14), so the host prefixes `detail` until that changes; the engine does not.
8. **Usage frequency is an input** (`CompletionOptions::usage`), not a lookup: the engine stays pure and the app decides what history to count.

## Consequences

- Statements the lexer reads wrongly (a dollar-quoted body, an unterminated string earlier in the statement) give no or wrong suggestions; strings and comments suppress completion.
- Function calls are completed by name and arity only; overloads share one entry (`(+N more)`), and parameter info shows all of them.
- Built-in functions come from a short static table (`data.rs`), not from the server's catalog; a model function of the same name replaces the entry.
- Latency was 11 ms p95 on the 10k-table fixture in a release build (the gate is in 11m).
