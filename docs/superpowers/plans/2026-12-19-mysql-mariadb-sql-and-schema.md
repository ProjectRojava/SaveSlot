# MySQL and MariaDB: editing, SQL language and schema tools (16e–16h) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A MySQL or MariaDB table can be browsed, filtered and edited with the same guarantees as PostgreSQL; scripts for these servers lex, split and parse under the server's real `sql_mode`; completion, resolution and inspections know MySQL's name rules; the Phase 14 schema tools read and write MySQL and MariaDB DDL.

**Architecture:** The planners in `saveslot-core` (page, keyset, filter, edit, search) stop hard-coding PostgreSQL's quoting and `IS NOT DISTINCT FROM`: they ask the `Dialect`, and PostgreSQL's output stays byte-identical (its snapshots pin that). Applying a plan on MySQL is a driver function in `saveslot-mysql` served by the existing actor (`Command::Apply`, `Command::RunSchema`). `saveslot-sql` gets a MySQL/MariaDB dialect carrying the server's mode (Copy, so the existing `parse(text, dialect)` API holds). `saveslot-lang` and `saveslot-schema` add a MySQL branch beside the PostgreSQL and SQLite ones.

**Tech Stack:** Rust 1.100 edition 2024, `mysql_async` 0.37.1 (through `saveslot-mysql`), rowan CST (`saveslot-sql`), the Docker test servers of 16a.

**Spec:** [16e](../../phases/v0.9/phase-16e-grid-editing-transactions.md), [16f](../../phases/v0.9/phase-16f-lexer-and-grammar.md), [16g](../../phases/v0.9/phase-16g-semantics-and-inspections.md), [16h](../../phases/v0.9/phase-16h-ddl-and-diff.md); parent [Phase 16](../../phases/v0.9/phase-16-mysql-mariadb.md); [ADR-082](../../decisions/ADR-082-mysql-driver.md), [ADR-083](../../decisions/ADR-083-mysql-and-mariadb-dialects.md). Builds on `2026-12-18-mysql-mariadb-foundation.md` (16a–16d, committed as `5093bd5`).

## Global Constraints

- Edition 2024, MSRV 1.100; `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `./scripts/check-deps.sh` must pass.
- No `unwrap`/`expect`/`panic!`/failing indexing on server, user or file data; typed error enums per layer; UI text only at the UI edge. Slices and strings respect UTF-8 boundaries (the lexer is fuzz/property tested for this).
- PostgreSQL, CockroachDB and SQLite output of every planner stays **byte-identical**: existing snapshot and unit tests must pass unedited except where a task says a snapshot gains a field.
- The UI branches on `Capabilities`, never `EngineKind` (`check-deps.sh` enforces it). `saveslot-app` never depends on `saveslot-mysql` or `tokio`.
- Values travel as text; parameters are never concatenated into SQL; identifiers go through `Dialect::quote_ident`. Planners emit `$n`; `positionalize` rewrites to `?` at the driver edge (ADR-083).
- Read-only profiles refuse before `BEGIN`; retry only deadlock (1213, SQLSTATE `40001`) and lock-wait timeout (1205), bounded with backoff; never retry a lost connection at `COMMIT` (ambiguous).
- Tests that touch a server read `SAVESLOT_TEST_MYSQL_URL`, `SAVESLOT_TEST_MARIADB_URL` (and the TLS twins) and skip when unset; test tables are prefixed `phaseN_` and dropped afterwards; the `saveslot` test user cannot create databases (use `Target::create_private_database`).
- Every non-obvious decision gets an ADR/ADR-083 section (next free ADR number: ADR-084); every user-visible feature gets a page in `docs/user/`.
- SaveSlot stays 0.x; never write a 1.x version anywhere.
- Every task updates `CHANGELOG.md` under `## [Unreleased]` (user-visible items for users, the rest under `### Internal`).
- Nothing is committed or pushed unless the owner asks. Final verification is one full `cargo test --workspace` run (about ten minutes), no repeats or flake hunts; re-run only failed targets after a fix.
- A conformance skip whose reason names a subphase delivered here (16e–16h) is removed in the task that delivers it; a skip for 16i/16j/16k stays with its reason.

## Review Focus

1. **Optimistic checks must see case and trailing-space changes.** `CAST(x AS CHAR) <=> 'abc'` equals `'ABC'` and `'abc '`; a concurrent edit that only changes case must be a conflict, never applied over (Task 3).
2. **Identifier quoting in every planner.** A table `a"b`, a column `` a`b `` and a schema named like a keyword must plan and run under default mode and `ANSI_QUOTES` on both servers; a `"` left in generated SQL is a string literal in MySQL and silently changes meaning (Task 1).
3. **Statements that commit on their own.** `BEGIN`/`START TRANSACTION` inside an open transaction, `SET autocommit = 1`, `LOCK TABLES`, `ALTER USER`, `ANALYZE TABLE`, and DDL commit the open transaction; an unknown statement must warn rather than pass silently, and autocommit mode must never warn (Task 5).
4. **Lexing never hides or splits code.** `/*!50000 … */`, `/*M! … */`, an unterminated `/*!`, `DELIMITER` followed by an odd delimiter (`$$`, `//`, `;;`), `--x` (not a comment in MySQL), `"…"` under `ANSI_QUOTES`, backslash before the closing quote under `NO_BACKSLASH_ESCAPES`; tokens always concatenate back to the input and never split a UTF-8 character (Tasks 7–8).
5. **DDL round trip and half-applied migrations.** `int(11)` vs `int`, display widths, default charset/collation, `AUTO_INCREMENT` counters, invisible and generated columns, `ON UPDATE CURRENT_TIMESTAMP`, expression defaults: model → DDL → apply → introspect → diff must be empty; and a migration whose statement N fails must report statements 1..N-1 as applied because MySQL DDL cannot roll back (Tasks 14–16).

---

## Phase 16e: Grid, editing and transactions

### Task 1: Dialect-aware planners

**Files:**
- Modify: `crates/saveslot-core/src/dialect.rs` (trait), `mysql.rs`, `page.rs`, `keyset.rs`, `filter.rs`, `order_text.rs`, `data_search.rs`, `fk_nav.rs`, `aggregate.rs`, `value_edit.rs` as needed, `crates/saveslot-pg/src/introspect.rs`
- Test: unit tests beside each, plus `crates/saveslot-conformance/tests/{conformance,keyset,value_filter,data_search,data_search_perf,fk_navigation,aggregates}.rs` (remove their MySQL skips)

**Interfaces:**
- Produces on `Dialect` (defaults give today's PostgreSQL text): `fn not_distinct(&self, a: &str, b: &str) -> String` (`a IS NOT DISTINCT FROM b`; MySQL `a <=> b`); `fn exact_text_expr(&self, expr: &str) -> String` (PG: `text_expr`; MySQL: `CAST(expr AS BINARY)`); `fn row_alias(&self) -> String` (the quoted `_t` alias via `quote_ident`); `fn limit_param(&self, n: usize) -> String`.
- Every planner function that quoted with `saveslot_core::quote_ident` takes the dialect it already receives (or gains a `&dyn Dialect` parameter) and calls `d.quote_ident`.
- Consumes: `Dialect::quote_ident`, `text_expr`, `typed_param` (ADR-083).

- [ ] **Step 1: Failing tests.** In `page.rs`, `keyset.rs`, `filter.rs`: `fn mysql_page_query_quotes_with_backticks_and_aliases_the_table`, a keyset query with composite key and a descending column, a filter with `IN`, `LIKE … ESCAPE`, `IS NULL`, each asserting the exact SQL text; `fn a_name_with_a_quote_and_a_backtick_is_quoted_per_dialect` (table `` a`b `` and `a"b`) for every dialect. Run `cargo test -p saveslot-core --lib`; Expected: new tests FAIL (double quotes in the MySQL SQL).
- [ ] **Step 2: Add the four `Dialect` methods** with PostgreSQL defaults; implement the MySQL ones in `mysql.rs`.
- [ ] **Step 3: Replace every `quote_ident` call in the planners listed above** with `d.quote_ident(...)`; change `"_t"` literals to `d.row_alias()`; `LIMIT $n::text::bigint` goes through `limit_param`. Mechanical; PostgreSQL strings must not change. Run `cargo test -p saveslot-core --lib`; Expected: all pass, PG snapshots untouched.
- [ ] **Step 4: Conformance.** Remove the MySQL skips whose reason says "16e" (paging, keyset, value filters, data search, fk navigation, aggregates, typed values) and run `cargo test -p saveslot-conformance --test conformance --test keyset --test value_filter --test data_search --test fk_navigation --test aggregates` with every server variable set. Fix what the MySQL servers reject in the planners (rule each in the ledger); where a PostgreSQL-only form is inherent (`::jsonb` operators, arrays), skip with the reason named. Expected: PASS on PostgreSQL, CockroachDB, SQLite, MySQL and MariaDB.
- [ ] **Step 5: CHANGELOG** (`### Internal`), commit step skipped (owner commits).

### Task 2: Typed cell values and reads per MySQL type

**Files:**
- Modify: `crates/saveslot-core/src/value.rs`, `value_edit.rs`, `crates/saveslot-core/src/page.rs` (select list), `crates/saveslot-pg/src/session/mysql.rs` (`column_meta`)
- Test: `crates/saveslot-conformance/tests/typed_values.rs` (remove the 16e skip), unit tests in `value.rs`

**Interfaces:**
- Produces: `ColumnMeta.type_name` → value category for every MySQL type (`tinyint(1)` stays a number, `bit` unsigned decimal, `year`, `enum`/`set`, `json`, spatial as WKT via `ST_AsText` only when the user opens the geo viewer, zero dates `0000-00-00` shown as text and editable as text, `time` up to `838:59:59`, `decimal(65,30)`, `bigint unsigned`).
- The select list reads a `FLOAT` as `CAST(col AS DOUBLE)` (carry-forward from ADR-083; PostgreSQL unchanged).

- [ ] **Step 1: Failing tests** `a_float_column_reads_back_the_value_it_stores` (16777216 round-trips, not `16777200`), `mysql_value_categories_cover_every_column_type`, and the un-skipped `typed_values` conformance cases. Run; Expected: FAIL.
- [ ] **Step 2: Implement** the category mapping and the float projection in the dialect's select-list hook (`Dialect::select_expr(col, type_name)`, default `text_expr`).
- [ ] **Step 3: Run** `cargo test -p saveslot-core --lib` and `cargo test -p saveslot-conformance --test typed_values`; Expected: PASS everywhere it runs.

### Task 3: Apply on MySQL and MariaDB

**Files:**
- Modify: `crates/saveslot-core/src/edit.rs` (planner), `crates/saveslot-mysql/src/lib.rs` (+ new `crates/saveslot-mysql/src/apply.rs`), `crates/saveslot-pg/src/session/mysql.rs` (`Command::Apply`), `crates/saveslot-pg/src/session.rs` (`ApplyChanges` read-only refusal already exists)
- Test: unit tests in `edit.rs`; `crates/saveslot-conformance/tests/{conformance,edit_apply}.rs` (remove the "applying edits arrives in 16e" skip)

**Interfaces:**
- Produces in `saveslot-core`: planned statements use `dialect.not_distinct` and `dialect.exact_text_expr` for optimistic checks (identity columns still compare with `=`), quote through the dialect, and drop `RETURNING 1` where `Capabilities::RETURNING` is absent. `PlannedStatement` gains `fetch_after: Option<FetchAfter>` with `pub struct FetchAfter { pub sql: String, pub params: Vec<Option<String>>, pub use_last_insert_id: bool }`: the re-select of the new row by identity (key columns bound), or by `LAST_INSERT_ID()` when the auto-increment key was left out. MariaDB (`RETURNING`) keeps `returning` and no `fetch_after`.
- Produces in `saveslot-mysql`: `pub async fn apply_plan(conn: &mut Connection, plan: &EditPlan, opts: ApplyOptions, no_backslash_escapes: bool) -> Result<ApplyOutcome, ApplyError>`: `START TRANSACTION`, each statement through `positionalize`, row count must equal `expect_rows` (the driver already sets `CLIENT_FOUND_ROWS`, so it means matched rows), `fetch_after` read inside the transaction, `COMMIT`; error 1213/1205 → rollback and retry with `backoff`; any failure around `COMMIT` is `ApplyError::Ambiguous`.

- [ ] **Step 1: Failing unit tests** in `edit.rs`: `mysql_update_compares_edited_columns_with_binary_and_null_safe_equality` (asserts `CAST(\`c\` AS BINARY) <=> CAST(? AS BINARY)` after positionalize), `mysql_insert_without_returning_carries_a_reselect_by_identity`, `mysql_insert_of_an_auto_increment_key_reselects_by_last_insert_id`, `mariadb_insert_keeps_returning`. Run `cargo test -p saveslot-core --lib edit`; Expected: FAIL.
- [ ] **Step 2: Implement the planner changes** (PostgreSQL output unchanged).
- [ ] **Step 3: Failing integration tests** in a new `crates/saveslot-conformance/tests/edit_mysql.rs` (MySQL and MariaDB targets): `an_insert_into_an_auto_increment_table_shows_the_generated_id`; `a_change_of_only_the_case_of_a_value_is_a_conflict`; `a_change_of_only_a_trailing_space_is_a_conflict`; `a_concurrent_change_marks_the_row_and_nothing_is_applied`; `a_deadlock_is_retried_and_succeeds` (two sessions lock rows in opposite order; the applying one retries); `a_read_only_session_refuses_before_begin`; `an_update_that_changes_nothing_still_counts_as_matched`; `a_lost_connection_at_commit_is_ambiguous_and_not_retried` (use `Chaos`-style hook the driver already exposes or kill the connection id from a side session). Run; Expected: FAIL (`apply is not available`).
- [ ] **Step 4: Implement `apply_plan`** and wire `Command::Apply` in the actor; remove the typed refusal and its test's expectation.
- [ ] **Step 5: Run** `cargo test -p saveslot-core --lib && cargo test -p saveslot-conformance --test edit_mysql --test conformance`; Expected: PASS. Mutation-check: comparing through `CAST(… AS CHAR)` fails the two case/space tests.

### Task 4: Transaction modes, isolation and savepoints

**Files:**
- Modify: `crates/saveslot-core/src/tx_mode.rs`, `crates/saveslot-core/src/engine.rs` (capability bits), `crates/saveslot-app/src/query_tab.rs` (uses of `begin_before`/`Savepoints`), `crates/saveslot-pg/src/session/mysql.rs` (transaction state already tracked from statement text)
- Test: unit tests in `tx_mode.rs`; `crates/saveslot-pg/tests/mysql_session.rs`; UI test in `crates/saveslot-app/src/ui_tests.rs`

**Interfaces:**
- Produces: `Isolation::begin_statements(self, caps: Capabilities) -> Vec<String>`: PostgreSQL/CockroachDB `["BEGIN"]` or `["BEGIN ISOLATION LEVEL x"]` as today; MySQL family `["SET TRANSACTION ISOLATION LEVEL x", "START TRANSACTION"]` (the `SET` applies to the next transaction only) or `["START TRANSACTION"]`. `Isolation::available` for MySQL and MariaDB: all four levels. `begin_before` returns `Option<Vec<String>>`; the app runs them in order. `Savepoints::create_sql`/`rollback_sql`/`release_sql` take the dialect's `quote_ident`.
- Capabilities `SAVEPOINTS` and `ISOLATION_LEVELS` already include the MySQL family (verify; add if missing).

- [ ] **Step 1: Failing tests:** `mysql_begin_sets_the_isolation_level_before_starting`, `mysql_savepoints_are_quoted_with_backticks`, `manual_mode_on_mysql_opens_a_transaction_before_a_write`, in `mysql_session.rs` `a_manual_transaction_can_be_rolled_back_and_a_savepoint_released` (real server). Run; Expected: FAIL.
- [ ] **Step 2: Implement**; update the one app call site to run every returned statement. PostgreSQL behaviour must not change (existing tests).
- [ ] **Step 3: Run** `cargo test -p saveslot-core --lib tx_mode && cargo test -p saveslot-pg --test mysql_session && cargo test -p saveslot-app --bin saveslot -- query_tab`; Expected: PASS.

### Task 5: Implicit commit classification and warning

**Files:**
- Modify: `crates/saveslot-core/src/guard.rs` (new `pub fn commits_implicitly(stmt: &str) -> bool`), `crates/saveslot-core/src/lib.rs` (re-export), `crates/saveslot-app/src/query_tab.rs` (ask before running), `crates/saveslot-app/locales` (UI text)
- Test: unit tests in `guard.rs`; UI test in `ui_tests.rs`

**Interfaces:**
- Produces: `commits_implicitly(stmt)` is true for DDL (`CREATE`/`ALTER`/`DROP`/`RENAME`/`TRUNCATE`), `BEGIN`/`START TRANSACTION`, `SET autocommit = 1` (and `ON`/`TRUE`), `LOCK TABLES`/`UNLOCK TABLES`, `ANALYZE`/`OPTIMIZE`/`REPAIR TABLE`, `CREATE|ALTER|DROP|RENAME USER`, `GRANT`/`REVOKE`/`SET PASSWORD`, `LOAD DATA` only with a DDL-like effect excluded (it does not commit); and false for `SELECT`, DML, `COMMIT`, `ROLLBACK`, `SAVEPOINT`. A statement it cannot classify (`Other`) is false: the warning is for known cases.
- UI: with capability `IMPLICIT_COMMIT_DDL`, a transaction open and mode Manual or Smart, the run asks: "This statement commits the open transaction." with Run/Cancel; never in autocommit, never without the capability.

- [ ] **Step 1: Failing tests:** ten positive and ten negative statements for `commits_implicitly` including comment-prefixed ones (`/* x */ ALTER …`, lower-case, `ALTER` inside a string is not a statement); UI test `the_implicit_commit_warning_appears_in_manual_mode_with_an_open_transaction_and_not_in_autocommit`. Run; Expected: FAIL.
- [ ] **Step 2: Implement** with the shared lexer (`tokenize`), then the app prompt through the existing confirm flow used for guard rails. Run the tests; Expected: PASS. Mutation-check: dropping the capability condition fails the PostgreSQL non-warning test.

### Task 6: Value editors for MySQL types, docs and 16e wrap-up

**Files:**
- Modify: `crates/saveslot-core/src/value_edit.rs` (editor kinds), `crates/saveslot-pg/src/describe.rs`/`saveslot-mysql/src/describe.rs` (enum and set labels from the column type), `crates/saveslot-app/src/` editor wiring as it exists for enums, `docs/user/editing-data.md`, `docs/user/transactions.md`, `docs/user/mysql-mariadb.md`, `docs/phases/v0.9/phase-16e-…md` (Status row), `CHANGELOG.md`
- Test: `crates/saveslot-conformance/tests/enum_labels.rs` (remove the MySQL skip), unit tests in `value_edit.rs`

**Interfaces:**
- Produces: `ENUM` → the existing pick-one editor with labels parsed from `enum('a','b')` (quotes doubled, `\'` and `''` handled); `SET` → pick-many editor writing `a,b`; `BIT(n)` → text editor validated as decimal or `b'…'`; `YEAR` and zero dates → text editors that accept `0000-00-00`; `JSON` → the existing JSON editor; spatial → read-only text.

- [ ] **Step 1: Failing tests:** `enum_labels_are_read_from_the_column_type_with_quotes_and_commas` (labels `it's`, `a,b`, empty string), `set_values_round_trip_through_the_picker`, the un-skipped enum conformance test. Run; Expected: FAIL.
- [ ] **Step 2: Implement; write docs** (implicit commits, auto-increment id shown after insert, `BINARY` conflict detection, no `RETURNING` on MySQL).
- [ ] **Step 3: 16e acceptance run:** `cargo test -p saveslot-conformance --test edit_mysql` shows the generated id on both servers. Expected: PASS.

---

## Phase 16f: Lexer and grammar

### Task 7: MySQL dialect and lexer configuration

**Files:**
- Modify: `crates/saveslot-sql/src/dialect.rs`, `lexer.rs`, `syntax_kind.rs`, `lib.rs`; `crates/saveslot-lang/src/lib.rs` (`sql_dialect`), call sites that pick a dialect from an engine (`saveslot-core/src/script.rs`, app); `crates/saveslot-core/src/mysql.rs` (`positionalize` switches to the lexer)
- Test: `crates/saveslot-sql/src/lexer.rs` tests, `crates/saveslot-sql/tests/lexer_properties.rs` (existing property tests gain MySQL configs)

**Interfaces:**
- Produces: `pub struct MySqlSyntax { pub mariadb: bool, pub ansi_quotes: bool, pub no_backslash_escapes: bool, pub version: u32 }` (Copy, Hash; `version` = major*10000+minor*100+patch, 0 = unknown, treated as newest) and variants `Dialect::MySql(MySqlSyntax)`; MariaDB is `MySql` with `mariadb: true`. `Dialect::lex_config()` gains `hash_comment`, `dash_dash_needs_space`, `ansi_quotes`, `backslash_escapes`, `user_variables`, `charset_introducer`, `versioned_comments: Option<VersionedComments { mariadb: bool, version: u32 }>`. `saveslot_lang::sql_dialect_for(engine: EngineKind, server: Option<&MySqlServerInfo>, version: Option<u32>) -> SqlDialect` (the old `sql_dialect(engine)` keeps working with the default mode).
- New `TokenKind`s only where needed: `UserVariable` (`@x`, `@'x'`, `@@a.b`), the `?` parameter is `Param`; `X'…'`, `0x…`, `B'…'`, `0b…`, `_utf8mb4'…'` are `String`/`Number` as the existing kinds allow.

- [ ] **Step 1: Failing tests** (names are the behaviours): `hash_starts_a_line_comment_in_mysql_and_not_in_postgres`, `double_dash_needs_a_space_in_mysql`, `ansi_quotes_make_double_quotes_an_identifier`, `without_ansi_quotes_double_quotes_are_a_string`, `a_backslash_escapes_the_quote_unless_no_backslash_escapes`, `a_version_comment_is_code_when_the_version_applies_and_a_comment_otherwise` (`/*!50000 `, `/*!80100`, `/*M!100100`, a plain `/*!` with no digits), `an_unterminated_version_comment_runs_to_the_end_and_is_flagged`, `user_and_system_variables_are_single_tokens`, `charset_introducers_and_hex_and_bit_literals`, and a property test that for any input and any of the sixteen configs the tokens concatenate back to the input and every boundary is a char boundary. Run `cargo test -p saveslot-sql`; Expected: FAIL.
- [ ] **Step 2: Implement** the config and lexing. A `/*!NNNNN … */` whose version applies lexes its inside as ordinary tokens (the `/*!NNNNN` and `*/` are trivia tokens); otherwise the whole thing is one `BlockComment`.
- [ ] **Step 3: Move `positionalize`** to the lexer (`tokenize` with the server's config) keeping every existing `positionalize` test green; delete its private scanner.
- [ ] **Step 4: Run** `cargo test -p saveslot-sql -p saveslot-core -p saveslot-lang --lib`; Expected: PASS, PostgreSQL and SQLite tests untouched.

### Task 8: Statement framing, `DELIMITER` and the `sql_mode` matrix

**Files:**
- Modify: `crates/saveslot-sql/src/statements.rs`, `grammar.rs` (client command node), `syntax_kind.rs`; `crates/saveslot-core/src/script.rs` (script pre-pass shares `DELIMITER`)
- Test: `crates/saveslot-sql/tests/mysql_framing.rs` (new)

**Interfaces:**
- Produces: `DELIMITER <text>` is a client command node (`SyntaxKind::DELIMITER_STMT`) like the psql meta-commands: it is not sent to the server; statements after it end at that delimiter (`$$`, `//`, `;;`), and `DELIMITER ;` restores. `StatementSpan.is_meta` is true for it so the runner skips it. A routine/trigger/event body with `BEGIN … END` and inner `;` under the default delimiter is one statement (compound statement framing by `BEGIN`/`END` depth, with `CASE … END CASE`, `IF … END IF`, `LOOP … END LOOP`, `WHILE`, `REPEAT … UNTIL … END REPEAT` balanced).

- [ ] **Step 1: Failing tests:** the `sql_mode` matrix (default, `ANSI_QUOTES`, `NO_BACKSLASH_ESCAPES`, both) over one script containing `'a\'; b'`, `"x;y"`, `` `a;b` ``, `# c;` and `-- c;`: the statement count equals what the server reads (assert against the live servers' `SELECT` of the same pieces in one conformance test using `Connection::query`'s result-set count); `delimiter_dollar_makes_a_routine_body_one_statement`; `delimiter_restores_with_semicolon`; `compound_blocks_nest` (a trigger containing `IF`, `CASE` and a loop); `an_unterminated_begin_runs_to_the_end_of_the_input`. Run; Expected: FAIL.
- [ ] **Step 2: Implement** in the splitter; keep PostgreSQL framing untouched.
- [ ] **Step 3: Wire the editor and the runner:** the query tab splits with the session's dialect from `ServerInfo` (`sql_dialect_for`); `DELIMITER` lines are skipped when sending. UI test `a_script_with_delimiter_runs_a_trigger_definition_as_one_statement` against MySQL and MariaDB.
- [ ] **Step 4: Run** `cargo test -p saveslot-sql --test mysql_framing && cargo test -p saveslot-app --bin saveslot -- delimiter`; Expected: PASS.

### Task 9: Grammar for MySQL and MariaDB

**Files:**
- Modify: `crates/saveslot-sql/src/grammar/{dml,select,expr,ddl}.rs` (and new `grammar/mysql_ddl.rs` for routine/trigger/event/table-option forms), `ast.rs`, `syntax_kind.rs`
- Test: `crates/saveslot-sql/tests/mysql_grammar.rs` (new): a fixture file `crates/saveslot-sql/tests/fixtures/mysql/*.sql`, one statement per case, each parsed with no error node; cases that must error are listed beside them.

**Interfaces:**
- Produces, under `Dialect::MySql(_)` only: `LIMIT a, b`; `ON DUPLICATE KEY UPDATE`; `REPLACE [INTO]`; `INSERT IGNORE`; multi-table `UPDATE t1 JOIN t2 … SET` and `DELETE t1 FROM t1 JOIN …`; index hints (`USE|IGNORE|FORCE INDEX|KEY [FOR JOIN|ORDER BY|GROUP BY] (…)`); `STRAIGHT_JOIN`; `->` and `->>` as binary operators; window functions, CTEs and `LATERAL` through the existing select grammar; table DDL with options (`ENGINE=`, `DEFAULT CHARSET=`, `COLLATE=`, `ROW_FORMAT=`, `AUTO_INCREMENT=`, `COMMENT=`), column attributes (`AUTO_INCREMENT`, `UNSIGNED`, `ON UPDATE`, `INVISIBLE`, `GENERATED ALWAYS AS (…) VIRTUAL|STORED`), inline and table-level indexes (`KEY`, `UNIQUE KEY`, `FULLTEXT`, `SPATIAL`, prefix lengths, `DESC`), `CREATE ROUTINE|TRIGGER|EVENT` with compound bodies (body parsed as statements); MariaDB (`mariadb: true`): `CREATE SEQUENCE`, `INSERT/DELETE … RETURNING`, `WITH SYSTEM VERSIONING`, `PERIOD FOR`.

- [ ] **Step 1: Failing tests:** one fixture group per bullet above, 5+ statements each (the existing grammar tests show the harness), plus `mysql_syntax_is_an_error_in_postgres` for `LIMIT 1, 2`, `REPLACE`, `ON DUPLICATE KEY UPDATE`. Run `cargo test -p saveslot-sql --test mysql_grammar`; Expected: FAIL.
- [ ] **Step 2: Implement feature by feature**, running the test after each group so a regression shows which feature broke it. Existing PostgreSQL and SQLite grammar tests must stay green.
- [ ] **Step 3: Update `saveslot-lang`** (walk/classify/guard) so the new node kinds classify (`REPLACE`, `INSERT IGNORE` are writes; `DELETE … JOIN` without `WHERE` is unbounded) with tests in `crates/saveslot-lang/src/guard.rs`'s test module. Run `cargo test -p saveslot-lang --lib`; Expected: PASS.

### Task 10: Boundary corpus and 16f wrap-up

**Files:**
- Create: `scripts/mysql-corpus.sh`, `crates/saveslot-sql/tests/mysql_corpus.rs`, `docs/decisions/ADR-084-mysql-lexer-and-corpus.md`
- Modify: `.gitignore` (`/target-corpus/`), `docs/user/mysql-mariadb.md`, `docs/phases/v0.9/phase-16f-…md` (Status), `CHANGELOG.md`

**Interfaces:**
- Produces: `scripts/mysql-corpus.sh [DIR]` downloads the `.test` files of the MySQL (`mysql/mysql-server`, `mysql-test/t`) and MariaDB (`MariaDB/server`, `mysql-test/main`) repositories at pinned release tags into `DIR` (default `target-corpus/`, git-ignored) and writes `DIR/{mysql,mariadb}/statements.jsonl`, one `{ "file", "start", "end" }` per statement as the test suite's own delimiting reads it (`--delimiter`, `DELIMITER`, `--error`, `--echo` lines excluded). The test `corpus_statement_boundaries_agree_with_the_test_suite` reads `SAVESLOT_MYSQL_CORPUS` (a directory) and fails below 97% per engine; unset, it skips with a message.
- ADR-084: why the corpus is fetched, not committed — the files are GPL-2.0 and SaveSlot's licence differs, so the repository holds the extraction script, the pinned tags and the measured numbers, never the files.

- [ ] **Step 1: Ask the owner before downloading** (a download of third-party files, about 40 MB) — see the plan hand-off; if declined, write the script and the test, mark the threshold unverified in the ledger and the phase doc, and go on.
- [ ] **Step 2: Failing test** with a tiny in-repo sample (10 invented statements in the same JSONL shape) proving the comparison logic and the 97% gate; then the script; then run against the downloaded corpus. Expected: both engines at or above 97%; below that, fix the lexer/splitter or list the disagreeing statement classes in ADR-084 and report the number.
- [ ] **Step 3: Docs:** `docs/user/mysql-mariadb.md` (`DELIMITER`, version comments, `sql_mode` effects on the editor), phase doc Status.

---

## Phase 16g: Semantics, completion and inspections

### Task 11: Name resolution and the MySQL catalog reads

**Files:**
- Modify: `crates/saveslot-lang/src/{analysis,scope,names,walk}.rs`, `crates/saveslot-pg/src/introspect.rs` (`list_relations`, `table_columns`, `estimate_rows` MySQL branches over `saveslot-mysql`), `crates/saveslot-mysql/src/` (queries), `crates/saveslot-core/src/mysql.rs` (`NameRules`)
- Test: unit tests in `saveslot-lang`; `crates/saveslot-conformance/tests/model_mysql.rs` additions

**Interfaces:**
- Produces: `pub struct NameRules { pub lower_case_table_names: u8, pub default_schema: Option<String> }` carried by `Analysis` input (built from `ServerInfo.mysql` and `ServerInfo.current_database`); table and schema comparison is case-sensitive for `0`, folded for `1` and `2`; columns, aliases, routines and triggers are always case-insensitive. `USE db` in a script pre-pass changes the default schema for the statements after it. `@x`, `@@x`, `@@session.x`, `@@global.x` are known variables, never unresolved names.

- [ ] **Step 1: Failing tests:** `table_names_are_case_sensitive_when_lower_case_table_names_is_zero` (and 1, 2), `columns_stay_case_insensitive_whatever_the_table_rule`, `use_changes_the_default_schema_for_following_statements`, `schema_qualified_names_resolve`, `variables_are_not_reported_unresolved`; conformance `completion_inputs_list_relations_and_columns_on_mysql` (replaces the PostgreSQL-path fallback the 16d ruling left). Run; Expected: FAIL.
- [ ] **Step 2: Implement** resolution and the three catalog reads (one query each, scoped by schema, no per-relation round trip). Run `cargo test -p saveslot-lang --lib && cargo test -p saveslot-conformance --test model_mysql`; Expected: PASS.

### Task 12: Completion and the MySQL inspections

**Files:**
- Modify: `crates/saveslot-lang/src/{completion,cursor}.rs`, `crates/saveslot-lang/src/inspect/` (new `mysql.rs`, registration), `docs/user/inspections.md` (regenerated by the project's generator; find it with `grep -rn inspections.md scripts crates/*/tests`)
- Test: `crates/saveslot-lang/src/completion_tests.rs`, `crates/saveslot-lang/src/inspect/` tests (five positive and five negative fixtures per new inspection)

**Interfaces:**
- Completion: table options after `)` in `CREATE TABLE`; index hints after a table reference; the target table's columns after `ON DUPLICATE KEY UPDATE`; JSON paths after `->`/`->>` (reuse `jsonpath.rs`).
- Inspections (ADR-073 framework): `implicit-commit-in-transaction` (uses `commits_implicitly` from Task 5; fires only when the script opened a transaction before it), `non-aggregated-column` (only when the server's `sql_mode` lacks `ONLY_FULL_GROUP_BY`), `unsupported-syntax-for-version` (extends the existing version inspection: `LATERAL` < 8.0.14, window functions/CTEs < 8.0 and MariaDB < 10.2, `CHECK` enforced < 8.0.16, `INVISIBLE` columns MySQL < 8.0.23 and MariaDB < 10.3, `RETURNING` on MySQL).

- [ ] **Step 1: Failing tests** for each completion context and each inspection (fixtures inline). Run; Expected: FAIL.
- [ ] **Step 2: Implement**; regenerate `docs/user/inspections.md`. Run `cargo test -p saveslot-lang --lib`; Expected: PASS, and the PostgreSQL inspection suites unchanged.

### Task 13: Completion budget and 16g wrap-up

**Files:**
- Modify: `crates/saveslot-lang/src/perf_gates.rs`, `crates/saveslot-conformance/tests/model_mysql_perf.rs` (completion measured on the loaded 10k-table model), `docs/user/mysql-mariadb.md`, phase doc Status, `CHANGELOG.md`

- [ ] **Step 1: Test** `completion_on_ten_thousand_mysql_tables_meets_the_postgres_budget` (same threshold constant as the PostgreSQL gate in `perf_gates.rs`; `#[ignore]` with the 10k fixture, plus a 1k variant that always runs). Run both; Expected: PASS within budget. If not, profile and fix in `completion.rs` (rule it), never raise the budget.
- [ ] **Step 2: Docs** (name case rules table), phase doc Status.

---

## Phase 16h: DDL generator and schema diff

### Task 14: DDL generator for MySQL and MariaDB

**Files:**
- Create: `crates/saveslot-schema/src/ddl/mysql.rs` (+ `ddl/mysql/` split by object kind if it passes ~600 lines), snapshots under `ddl/snapshots/`
- Modify: `crates/saveslot-schema/src/ddl.rs` (dispatch `EngineKind::MySql | MariaDb`), `crates/saveslot-schema/src/generate.rs` (proptest strategy for these engines), `crates/saveslot-schema/src/read_sql.rs` later
- Test: `crates/saveslot-schema/src/ddl/tests/mysql.rs`

**Interfaces:**
- Produces: `ddl::script` for MySQL/MariaDB writes tables (engine, charset, collation, row format, `AUTO_INCREMENT`, comment), columns (`UNSIGNED`, `AUTO_INCREMENT`, `ON UPDATE`, generated, invisible, per-column charset/collation, comments), indexes (prefix, desc, expression, fulltext, spatial, invisible), foreign keys with actions, checks (`ENFORCED`/`NOT ENFORCED` on MySQL), views (`ALGORITHM`, `DEFINER`, `SQL SECURITY` from `source` when it is a full statement, per ADR-083), routines/triggers/events (the stored `SHOW CREATE` source emitted as is, wrapped for `DELIMITER` only in script export), MariaDB sequences; identifiers through `dialect_for_server(...).quote_ident`. `DdlOptions` gains `algorithm: Option<OnlineAlgorithm>` and `lock: Option<OnlineLock>` (Task 17).

- [ ] **Step 1: Failing snapshot tests** per object kind and per engine (`mysql_create_table_with_options`, `mariadb_create_sequence`, `mysql_generated_and_invisible_columns`, `mysql_fk_with_actions`, `mysql_event`, `mysql_view_from_a_full_statement_source`). Run `cargo test -p saveslot-schema --lib ddl::tests::mysql`; Expected: FAIL (`Unsupported`/PostgreSQL text).
- [ ] **Step 2: Implement** the module. Types are written from the model's `type_name` as it came from `COLUMN_TYPE` (so `int unsigned`, `varchar(40)`, `enum('a','b')` are already MySQL text).
- [ ] **Step 3: Run** the schema crate tests; Expected: PASS, PostgreSQL and SQLite snapshots unchanged.

### Task 15: Diff normalisation, combined ALTER and the rebuild path

**Files:**
- Modify: `crates/saveslot-schema/src/normalize.rs`, `crates/saveslot-schema/src/diff.rs` (type spelling and default-charset normalisation for MySQL), `crates/saveslot-schema/src/ddl/mysql.rs` (alter), `crates/saveslot-schema/src/migration.rs` (describe text)
- Test: `crates/saveslot-schema/src/ddl/tests/mysql_alter.rs`, `diff.rs` tests

**Interfaces:**
- Produces: `normalize_mysql_type(t: &str, mariadb: bool) -> String` (drops display widths of integer types except `tinyint(1)` and `zerofill`, lower-cases keywords, canonicalises `integer`→`int`, `bool`→`tinyint(1)`, `numeric`→`decimal`, MariaDB `JSON` ↔ `longtext`); defaults compare after normalising `CURRENT_TIMESTAMP`/`now()`/`current_timestamp(0)`; table charset/collation compare against the schema default so an unchanged inherited charset is no difference. `ALTER TABLE` combines column, index and key changes into one statement (`ALTER TABLE t ADD COLUMN …, DROP COLUMN …, ADD INDEX …`); a change MySQL cannot alter in place (changing a generated column's expression of a stored column on MariaDB, moving a column between stored/virtual) goes through a rebuild: create `_saveslot_new`, copy columns that exist on both sides, drop old, rename — emitted with a preview warning, as SQLite's path does.

- [ ] **Step 1: Failing tests:** `int11_and_int_are_the_same_type`, `tinyint1_is_kept`, `an_inherited_charset_is_no_difference`, `several_column_changes_are_one_alter_statement`, `a_stored_to_virtual_change_goes_through_a_rebuild`, `rename_column_uses_rename_column_on_both_servers` (MariaDB < 10.5 uses `CHANGE`; branch on capability not version string), `drop_and_add_in_one_statement_orders_drop_before_add_of_the_same_name`. Run; Expected: FAIL.
- [ ] **Step 2: Implement.** Run `cargo test -p saveslot-schema`; Expected: PASS.

### Task 16: Runner without transactional DDL, and the preview

**Files:**
- Modify: `crates/saveslot-mysql/src/lib.rs` (+ new `schema_run.rs`), `crates/saveslot-pg/src/session/mysql.rs` (`Command::RunSchema`), `crates/saveslot-core/src/schema_change.rs`, `crates/saveslot-app/src/` (migration preview text, via capability `IMPLICIT_COMMIT_DDL`)
- Test: `crates/saveslot-conformance/tests/schema_run_mysql.rs` (new), unit tests in `schema_change.rs`

**Interfaces:**
- Produces: `saveslot_mysql::run_schema(conn, statements: &[SchemaStatement], no_backslash_escapes: bool) -> Result<SchemaOutcome, SchemaError>`: statement by statement in autocommit; first failure returns `SchemaError::Db { statement, applied, error }` with `applied` = statements that took effect; `atomic: true` requests are answered with a typed refusal naming `TRANSACTIONAL_DDL`. `schema_change` states, for engines without `TRANSACTIONAL_DDL`, that earlier statements stay applied on failure; the preview shows that sentence.

- [ ] **Step 1: Failing tests:** `a_failure_part_way_reports_the_statements_already_applied` (3rd of 4 statements fails; tables from 1 and 2 exist afterwards; error says `applied: 2`), `an_atomic_request_is_refused_on_mysql`, `the_preview_says_a_failure_leaves_earlier_statements_applied_when_ddl_is_not_transactional`. Run; Expected: FAIL.
- [ ] **Step 2: Implement**; remove the `RunSchema` refusal. Run the tests; Expected: PASS on MySQL 8.4 and MariaDB 11.8.

### Task 17: Online DDL options and the dialogs

**Files:**
- Modify: `crates/saveslot-schema/src/ddl.rs` (`DdlOptions`), `ddl/mysql.rs`, `crates/saveslot-schema/src/draft.rs`/`object_draft.rs` (MySQL fields), `crates/saveslot-app/src/table_dialog.rs` and the object dialogs (fields by capability), `crates/saveslot-core/src/engine.rs` (capability `ONLINE_DDL_OPTIONS`, `TABLE_OPTIONS`, `INVISIBLE_COLUMNS`, `EVENTS` exists)
- Test: unit tests in `ddl/tests/mysql_alter.rs`, `crates/saveslot-schema/src/draft.rs`, UI test in `ui_tests.rs`

**Interfaces:**
- Produces: `pub enum OnlineAlgorithm { Default, Instant, Inplace, Copy }`, `pub enum OnlineLock { Default, None, Shared, Exclusive }`, appended to `ALTER TABLE` and `CREATE INDEX`/`DROP INDEX` as `, ALGORITHM=…, LOCK=…`. A server refusal ("ALGORITHM=INSTANT is not supported …") is shown unchanged in the run error. The table dialog shows engine, charset, collation, row format, comment, `AUTO_INCREMENT` start, per-column `UNSIGNED`/auto-increment/invisible/on-update, and the algorithm/lock choice, each gated by a capability.

- [ ] **Step 1: Failing tests:** `algorithm_and_lock_are_appended_to_an_alter`, `an_unsupported_algorithm_error_reaches_the_user_unchanged` (real server: `ALGORITHM=INSTANT` on a change that cannot), `the_table_dialog_shows_mysql_fields_only_with_the_capabilities`, `the_table_dialog_creates_a_table_with_engine_charset_and_algorithm` (MySQL and MariaDB). Run; Expected: FAIL.
- [ ] **Step 2: Implement.** Run `cargo test -p saveslot-schema && cargo test -p saveslot-app --bin saveslot -- table_dialog`; Expected: PASS.

### Task 18: DDL to model, round-trip property, conformance and 16h wrap-up

**Files:**
- Modify: `crates/saveslot-schema/src/read_sql.rs` (MySQL/MariaDB DDL via `saveslot-sql`'s MySQL dialect, `DELIMITER`-wrapped routines), `crates/saveslot-conformance/tests/{ddl_kinds,ddl_property,table_draft,table_form_read,drop}.rs` (remove their 16h skips; those naming 16i/16k stay), `docs/user/schema-tools.md`, `docs/user/mysql-mariadb.md`, phase doc Status rows for 16e–16h, `docs/decisions/ADR-083-…md` ("DDL decisions (16h)"), `CHANGELOG.md`
- Test: `crates/saveslot-schema/src/read_sql.rs` tests; conformance `ddl_property` (model → DDL → apply → introspect → diff is empty, MySQL and MariaDB)

- [ ] **Step 1: Failing tests:** `mysql_ddl_with_delimiter_wrapped_routines_reads_into_a_model`, `a_ddl_folder_compared_with_a_live_mysql_database_shows_only_real_differences`, the un-skipped conformance cases (`schema compare of two MySQL schemas produces a script that, applied, leaves no difference`, same for MariaDB), the property test on both engines. Run; Expected: FAIL.
- [ ] **Step 2: Implement**; fix what the property test finds (each fix gets a named regression test and a ledger line). Run `cargo test -p saveslot-schema && cargo test -p saveslot-conformance --test ddl_kinds --test ddl_property --test table_draft --test table_form_read --test drop`; Expected: PASS where the server variables are set.
- [ ] **Step 3: Docs and Status rows** (no phase marked complete).
