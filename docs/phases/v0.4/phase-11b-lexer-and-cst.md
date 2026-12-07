# Phase 11b: `saveslot-sql` lexer, CST and statement framing

| | |
|---|---|
| **Parent** | [Phase 11](phase-11-language-engine.md) §11.2 (part) |
| **Depends on** | 11a (ADR-022) |
| **Unblocks** | 11c, 11d, 11f, 11m |
| **Size** | L |

## Goal

A new `saveslot-sql` crate that turns any text into a lossless `rowan` tree. Every statement is a known node or `OPAQUE_STMT`, and the parser's statement ranges replace the v0.1 splitter.

## Work

- [ ] Create `crates/saveslot-sql`: no workspace dependencies, `unsafe` forbidden, wired into `check-deps.sh`.
- [ ] Move `saveslot-core/src/sql/lexer.rs` here and extend it: numeric forms (`1_000`, `0x`, `0o`, `0b`), bit strings, `U&''` / `U&""` with `UESCAPE`, multi-char and custom operators, `$n`, dialect-configurable parameter tokens (`:name`, `?`, `${var}`), psql meta-commands (`\set`, `\gexec`) as one token. Never panics; every byte in exactly one token.
- [ ] `SyntaxKind` enum (tokens and nodes), `Dialect` enum (PG / CRDB / SQLite) and keyword tables with reserved/unreserved classes.
- [ ] Event-based parser infrastructure: `Start/Token/Finish/Error` events, `Marker` with precede, trivia attachment, tree builder.
- [ ] Statement framing: split into statements, classify the first keyword, build a known node or `OPAQUE_STMT`. Dollar-quoted bodies and `BEGIN … END` blocks stay one statement.
- [ ] Error recovery base: synchronise on `;` and clause keywords; `ERROR` nodes never swallow the next statement.
- [ ] `statements(text) -> Vec<StatementSpan>` and `statement_at(text, offset)` with the same contract as the splitter. Switch `saveslot-app` and `saveslot-core` callers over, keep the splitter's tests as regression tests, then delete the old splitter and lexer from core. Keep the pure helpers that don't belong to framing (`byte_to_line_col`, `command_tag`, …) where they are or move them deliberately.

## Tests

- Lexer property tests: contiguous cover, UTF-8 boundaries, no panic.
- Tree property test: concatenated token text equals the input.
- All v0.1 splitter tests pass against the new framing.
- `tests/recovery/*.sql` first cases (unterminated string, missing `;`, stray `)`).

## Acceptance

1. `tree.text() == input` for arbitrary input.
2. Existing splitter test suite is green on the new implementation, and the old code is gone.
3. Run-at-caret in the app behaves as before.
4. fmt, clippy, `check-deps.sh` and the full test suite pass.
