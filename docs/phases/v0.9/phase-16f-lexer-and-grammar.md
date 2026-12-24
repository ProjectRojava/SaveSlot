# Phase 16f: Lexer and grammar

| | |
|---|---|
| **Parent** | [Phase 16](phase-16-mysql-mariadb.md) §16.4 |
| **Depends on** | 16a (ADR-083) |
| **Unblocks** | 16g, 16h |
| **Size** | L |

## Goal

Scripts written for MySQL and MariaDB split into the right statements and parse into the CST, under the `sql_mode` the server actually runs with, so highlighting, folding, running the statement at the caret and everything built on the analysis work for them.

## Work

- [ ] **Lexer** (`saveslot-sql`, configured from `ServerInfo`, ADR-083):
  - Backtick identifiers; `"…"` as identifier under `ANSI_QUOTES`, as string otherwise.
  - `#` and `-- ` comments (MySQL requires the space after `--`).
  - `/*! … */` and `/*!NNNNN … */` version-conditional comments: lexed as code when the version applies, as a comment otherwise; MariaDB's `/*M! … */`.
  - Backslash escapes in strings unless `NO_BACKSLASH_ESCAPES`; `_charset'…'` introducers; `X'…'`, `0x…`, `B'…'`, `0b…` literals.
  - User variables `@x`, `@'x'`, system variables `@@x`, `@@session.x`; `?` parameters.
  - `DELIMITER` as a client command in the statement splitter, so routine bodies are one statement.
- [ ] **Grammar** (feature flags over the one grammar, ADR-022): `LIMIT a, b` and `LIMIT … OFFSET`; `ON DUPLICATE KEY UPDATE`; `REPLACE`; `INSERT IGNORE`; multi-table `UPDATE` and `DELETE`; index hints; `STRAIGHT_JOIN`; window functions, CTEs, `LATERAL` (8.0.14+); `->` and `->>`; DDL for tables (engine and table options), indexes, views, routines (compound statements as bodies), triggers and events; MariaDB sequences, `RETURNING` and system-versioned table syntax.
- [ ] **Corpus:** statements extracted from the MySQL and MariaDB test suites' `.test` files, committed with a script that re-extracts them. Statement-boundary agreement ≥ 97% for each engine, measured against the suites' own delimiting (there is no `pg_query` oracle).

## Tests

- Unit and property: every new token kind; UTF-8 boundaries under the existing lexer fuzz/property tests with MySQL configs.
- `sql_mode` matrix (default, `ANSI_QUOTES`, `NO_BACKSLASH_ESCAPES`, both): the same script lexes as the server would read it.
- Version-conditional comments across the version boundary.
- Corpus thresholds per engine, as a test that fails below 97%.

## Acceptance

Parent criterion 2, boundary half: corpus thresholds met for MySQL and MariaDB; the `sql_mode` matrix passes.

## Docs

`docs/user/mysql-mariadb.md`: `DELIMITER`, version comments, how `sql_mode` affects the editor.
