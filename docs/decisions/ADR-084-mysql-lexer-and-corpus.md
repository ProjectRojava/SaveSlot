# ADR-084: MySQL and MariaDB lexing, statement framing and the boundary corpus

- **Status:** Accepted for Phase 16f. Builds on ADR-022 (lexer and parser), ADR-083 (dialects and server facts).

## Lexing

- One lexer serves every engine. `Dialect::MySql(MySqlSyntax { mariadb, ansi_quotes, no_backslash_escapes, version })` turns on what MySQL and MariaDB read differently: `#` comments, `-- ` comments (the second dash needs a following space), backtick names, `@var` and `@@system.var` as one token, `_charset'…'` introducers, `$` as a word character (so a `$1` marker stays a marker), no nested block comments, no dollar quotes, and a fixed list of operators (`<=>`, `->`, `->>`, `:=`).
- **`sql_mode` changes what a quote is.** `ANSI_QUOTES` makes `"x"` a name; `NO_BACKSLASH_ESCAPES` makes `\` an ordinary character. Both come from the session (`ServerInfo::sql_dialect()`), so a statement is framed as the connected server reads it. Code that has no session uses the default mode.
- **Executable comments.** `/*!NNNNN … */` (and MariaDB's `/*M!NNNNN … */`) run on a server at or above the version. When they apply, the opener and the closing `*/` are comment tokens and what is inside is code, so a `;` inside ends a statement. A comment for a newer version is one comment. An unterminated applying comment is one comment to the end of the text, so nothing after it is read as a statement of its own.
- **`DELIMITER x`** at the start of a line, between statements, is a client command: one token, a `DELIMITER_STMT` node, `StatementSpan.is_meta`, never sent. The delimiter is held in the lexer configuration (a short inline string, so the configuration stays `Copy`) because a word ends at the delimiter (`END$$`). `ScriptSplitter` carries it between chunks. Anywhere else the word is a name.

## Framing compound statements

A `CREATE` of a procedure, function, trigger or event, and MariaDB's `BEGIN NOT ATOMIC`, are framed by depth: `BEGIN`, `CASE` and a statement-start `IF`, `WHILE`, `LOOP` or `REPEAT` open a level and every `END` closes one, so a `;` inside ends nothing. The openers are only counted where a statement can start, so `IF(a, b, c)` and `REPEAT('a', 3)` open nothing. An unterminated block runs to the end of the text and reports a missing `END`. The body is kept as written: nothing reads inside it yet.

PostgreSQL framing is untouched. `REPLACE` is reported as an error there (and on CockroachDB), as `LIMIT 1, 2` and the other MySQL forms are.

## The boundary corpus

`scripts/mysql-corpus.sh` fetches the `.test` files of the MySQL test suite (`mysql/mysql-server`, tag `mysql-8.4.3`, `mysql-test/t`) and the MariaDB suite (`MariaDB/server`, tag `mariadb-11.8.1`, `mysql-test/main`) into `target-corpus/` (git-ignored), about 40 MB of files, and writes the statements as mysqltest delimits them. `crates/saveslot-sql/tests/mysql_corpus.rs` (`SAVESLOT_MYSQL_CORPUS=target-corpus`) joins each file's statements back into a script, splits it with `split_dialect`, and counts the statements found at the same place. Comments around a statement and a `;` after it do not count against it. Below 97% for either engine fails.

**Why fetched, not committed.** The files are GPL-2.0 and SaveSlot's licence differs. The repository holds the script, the pinned tags and the numbers below, never the files.

**Measured** (Phase 16f, default `sql_mode`, UTF-8 files only):

| Engine | Statements compared | Agree | Share |
| --- | --- | --- | --- |
| MySQL 8.4.3 suite | 122,768 | 122,054 | 99.42% |
| MariaDB 11.8.1 suite | 133,999 | 133,386 | 99.54% |

**What differs** (about 1,300 statements per run, most in a few files):

- `sp-error.test` and `sp-external.test` (about 75% of all differences): routines that are wrong on purpose (a label after `END` that does not match, a body in an external language, an `END` missing). One broken body spoils the framing of what follows in the same file.
- Executable comments for a version that does not apply (`/*!99999 … */`): the server sees a comment, mysqltest sends it, and there is no statement to find.
- Test-suite oddities: `multi_statement.test` (a delimiter written as `;'abcd'`), `mysqltest.test`, and a few `REPEAT … END REPEAT` blocks outside any routine, which are not statements.

A sample of fourteen of the rest showed no case of a `;` hidden by a quote or comment being read as a statement end, or the reverse; the remainder was not read one by one.

## Not done

- Statements are framed with the default `sql_mode`; a test that sets `ANSI_QUOTES` itself is read with it off. The `sql_mode` matrix is tested against live servers instead (`saveslot-conformance/tests/mysql_framing.rs`).
- Latin-1 test files are skipped.
