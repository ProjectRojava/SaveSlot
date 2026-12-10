# Phase 11i: Formatter

| | |
|---|---|
| **Parent** | [Phase 11](phase-11-language-engine.md) §11.4 (ED-6) |
| **Depends on** | 11c, 11d; ADR-024 from 11a |
| **Unblocks** | 11k (format command), 11m (formatter fuzz) |
| **Size** | L |

## Goal

A CST-based formatter that is idempotent and never loses a comment or changes meaning. It lives in `saveslot-lang` (or `saveslot-sql` if the ADR decides so) and is independent of the editor.

## Work

- [x] Pretty-printer over the CST with a width-aware layout engine (group, indent, soft break).
- [x] Style keys in `code-style.toml`: keyword case, identifier case (unquoted only), function name case, indent size, comma position, `AND`/`OR` placement, max line width, align aliases, align `=` in `SET`, per-clause wrap rules, blank lines between statements.
- [x] Comment preservation: line and block comments attach to the nearest node and survive in place (trailing comments stay trailing).
- [x] `OPAQUE_STMT` and dollar-quoted bodies are emitted verbatim; `ERROR` regions are left untouched. A file with syntax errors formats what it can.
- [x] Format selection (snaps to whole statements) and format file.
- [x] Settings loader for `code-style.toml` with typed errors and defaults; user doc section.

## Tests

- Style-matrix snapshots (each key toggled over a shared fixture set).
- Property: `format(format(x)) == format(x)`.
- Property: token stream preserved modulo whitespace and keyword/identifier case; every comment present.
- Corpus idempotence run arrives with 11m.

## Acceptance

Criterion 4 on the fixtures available at this point (full corpus confirmed in 11m); documented defaults.

## Implementation notes

Style model and invariants are in [ADR-024](../../decisions/ADR-024-formatter-style-model.md); the user page is `docs/user/formatting.md`. Code: `saveslot-lang::format` (`doc.rs` layout engine, `build.rs` tree walk, `style.rs` and the `code-style.toml` reader, `mod.rs` file and range entry points: `format_text`, `format_range`).

- The tree is walked in token order and each token is emitted once; layout comes from the node kinds. Each statement is formatted on its own and compared with the original (tokens, comments in order, words in lower case); a statement that fails the comparison is kept as written, so a formatter bug costs layout, never meaning.
- Differences from the plan: the wrap rules are a `[wrap]` table (`select_list`, `where`, `join`, `values`). Lists inside parentheses always end lines with the comma (`comma_position` applies to clauses). Long lists of literals fill lines instead of one item per line. `DDL`, session and transaction statements are laid out inline except that `CREATE TABLE` puts one column per line, and keyword case there uses the reserved-word list plus a short list of DDL words. Style is parsed with `toml`; reading the file from disk belongs to the app.
- Tests: fixtures for 50+ statements across Postgres, SQLite and CockroachDB under eight styles (no fallback, idempotent, tokens and comments preserved), a style matrix, and generated queries (property tests, also run at 5000 cases once).
- Not done: format on save and the editor commands (11k); the corpus idempotence run and the fuzz target (11m); `COPY`, `EXPLAIN`, `CALL`, `DO` and other opaque statements are never reformatted.
- Not verified: no real window, and no real-world corpus yet, so unusual statements may fall back to their original layout.
