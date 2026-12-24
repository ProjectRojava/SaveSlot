# MySQL and MariaDB foundation (16a–16d) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** MySQL and MariaDB profiles connect, run and cancel statements through `SessionHandle`, support TLS, proxies, sockets and `~/.my.cnf`, and fill the explorer model from their catalogs.

**Architecture:** A new `saveslot-mysql` crate holds the driver behind an `Engine`-shaped async API that hides which library was chosen. `saveslot-pg` dispatches `MySql`/`MariaDb` profiles to it as it does SQLite (ADR-018): a third actor kind next to the tokio-postgres one and the SQLite thread. Anything decidable without a server (URLs, capabilities, dialect, error positions, `my.cnf`, fingerprints) is pure code in `saveslot-core`/`saveslot-model`.

**Tech Stack:** Rust 1.100 edition 2024, tokio (driver runtime only), `mysql_async` or `sqlx` (chosen by ADR-082 in Task 3), rustls, Docker for the test servers.

**Spec:** [16a](../../phases/v0.9/phase-16a-spikes-and-adrs.md), [16b](../../phases/v0.9/phase-16b-driver.md), [16c](../../phases/v0.9/phase-16c-connection-features.md), [16d](../../phases/v0.9/phase-16d-object-model.md); parent [Phase 16](../../phases/v0.9/phase-16-mysql-mariadb.md).

## Global Constraints

- Edition 2024, MSRV 1.100; `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `./scripts/check-deps.sh` must pass.
- No `unwrap`/`expect`/`panic!`/failing indexing on server, user or file data; typed error enums per layer; UI text only at the UI edge.
- `saveslot-mysql` has no GPUI and no workspace dependency beyond `saveslot-core`, `saveslot-model`, `saveslot-net`; `saveslot-app` never depends on it or on `tokio`.
- The UI branches on `Capabilities`, never `EngineKind` (ADR-017; `check-deps.sh` enforces it).
- Values travel as text (ADR-003); parameters never concatenated into SQL; identifiers through `Dialect::quote_ident`.
- Passwords only in the keychain or `~/.my.cnf`; never in logs, history, test output or process arguments.
- Tests that touch a server read `SAVESLOT_TEST_MYSQL_URL`, `SAVESLOT_TEST_MYSQL_TLS_URL`, `SAVESLOT_TEST_MARIADB_URL`, `SAVESLOT_TEST_MARIADB_TLS_URL` and skip themselves when unset; test tables are prefixed `phase16_` and dropped afterwards.
- SaveSlot stays 0.x; never write a 1.x version anywhere.
- Every task updates `CHANGELOG.md` under `## [Unreleased]` (user-visible items for users, the rest under `### Internal`).
- Nothing is committed or pushed unless the owner asks. Final verification is one full `cargo test --workspace` run (about ten minutes at most), no repeats or flake hunts.

## Review Focus

1. **Parameter order.** MySQL binds `?` by position; the planners number `$n`. A plan that reuses `$1` would silently bind the wrong values. Expectation: the dialect rejects a plan that reuses or reorders placeholders instead of running it (Task 4).
2. **Quoting under `sql_mode`.** `NO_BACKSLASH_ESCAPES` and `ANSI_QUOTES` change what `'a\'b'` and `"x"` mean. Expectation: generated literals and identifiers round-trip a value containing `\`, `'`, `"` and `` ` `` under each mode (Task 4, Task 7).
3. **Text fidelity at the extremes.** `DECIMAL(65,30)`, `BIGINT UNSIGNED` maximum, `0000-00-00`, `TIME` of 838:59:59, `BIT(64)`, binary and 4-byte UTF-8 must arrive unchanged, never as a parse error or a rounded float (Task 5).
4. **Cancel hits the right connection.** `KILL QUERY` names a connection id; after a reconnect or a finished statement a stale id must not kill someone else's query, and an idle session must not be "cancelled" forever (Task 7).
5. **Read-only fails closed, flavour from the server.** If `SET SESSION TRANSACTION READ ONLY` fails the connect fails; the flavour comes from the version string (`MariaDB` inside it), never from the URL scheme alone, so a `mysql://` URL to a MariaDB server gets MariaDB capabilities (Tasks 4 and 6).

---

## Phase 16a: Test servers, driver choice, text formats, decisions

### Task 1: Test servers and variables

**Files:**
- Modify: `dev/docker-compose.yml`, `.github/workflows/integration.yml`, `.github/workflows/nightly.yml`, `CLAUDE.md`, `justfile` (if `db-up` lists services), `CHANGELOG.md`
- Create: `dev/mysql/README.md` (ports, versions, how to export the variables)

**Interfaces:**
- Produces: running servers and URLs `mysql://saveslot:saveslot@localhost:33084/saveslot` (MySQL 8.4), `…:33080/…` (8.0), `…:33090/…` (latest), `mariadb://saveslot:saveslot@localhost:33118/saveslot` (11.8), `…:33110/…` (10.11); TLS variants on `33184` (MySQL 8.4) and `33218` (MariaDB 11.8) with the server certificates from `dev/certs`.

- [ ] **Step 1: Add compose services** `mysql80`, `mysql84`, `mysql-latest`, `mariadb1011`, `mariadb118`, and profile `tls` with `mysql84-tls`, `mariadb118-tls`; user, password and database `saveslot`; healthchecks with `mysqladmin ping` / `healthcheck.sh --connect`; the TLS ones mount `dev/certs` read-only and start with `--require-secure-transport=ON --ssl-ca/--ssl-cert/--ssl-key`.
- [ ] **Step 2: Run** `docker compose -f dev/docker-compose.yml up -d mysql84 mariadb118` then `docker exec` a `SELECT VERSION()` in each. Expected: 8.4.x and 11.8.x, both healthy.
- [ ] **Step 3: Extend `dev/certs/generate.sh`** if the PostgreSQL key format is not readable by MySQL/MariaDB; verify with the TLS services (`SHOW STATUS LIKE 'Ssl_cipher'` non-empty over a TLS client).
- [ ] **Step 4: CI.** `integration.yml` gets service containers for the newest MySQL and MariaDB per pull request; `nightly.yml` runs the full version matrix. Add the four variables to both workflows' test steps.
- [ ] **Step 5: CLAUDE.md** lists the four variables next to the existing ones and says "PostgreSQL and CockroachDB" becomes "every engine whose capability applies" for the both-engines rule. CHANGELOG `### Internal`.

### Task 2: Driver comparison spike

**Files:**
- Create: `spikes/mysql-driver/Cargo.toml` (own `[workspace]`, excluded from the workspace like the other spikes), `spikes/mysql-driver/src/bin/mysql_async.rs`, `spikes/mysql-driver/src/bin/sqlx.rs`, `spikes/mysql-driver/RESULTS.md`

**Interfaces:**
- Produces: for each candidate, a pass/fail/gap row for every ADR-082 criterion in `RESULTS.md`, measured against MySQL 8.4 and MariaDB 11.8 (Task 1's servers).

- [ ] **Step 1: One probe per criterion in each binary**, printing `PASS|FAIL|GAP <criterion> <detail>`: text protocol returns `DECIMAL(65,30)`, `BIGINT UNSIGNED` max, `0000-00-00`, `BIT(8)` as strings with no client-side conversion; column origin table and name from result metadata; streaming 1 M rows with peak RSS under 50 MB above baseline; `KILL QUERY` of `SELECT SLEEP(60)` from a second connection returns within 1 s; TLS with a custom CA through rustls (not native-tls/OpenSSL) and a wrong host name rejected; auth against `caching_sha2_password`, `mysql_native_password` (MySQL) and `ed25519` (MariaDB); multi-statement with two result sets; `LOAD DATA LOCAL INFILE` from an in-memory reader; connect through a caller-supplied stream (the `saveslot-net` proxy returns a connected stream); runs on a tokio runtime the caller owns.
- [ ] **Step 2: Run both** against both servers: `cargo run --manifest-path spikes/mysql-driver/Cargo.toml --bin mysql_async` (and `sqlx`). Expected: a full table of rows per binary, no panics.
- [ ] **Step 3: Fill `RESULTS.md`** with the table and the gaps.

### Task 3: ADR-082 (driver) — checkpoint

**Files:**
- Create: `docs/decisions/ADR-082-mysql-driver.md`
- Modify: `docs/decisions/spikes.md` (rows for the driver spike), `CHANGELOG.md`

- [ ] **Step 1: Write ADR-082** from `RESULTS.md`: the pick, the rejected one, each gap with its fallback (for example "no per-statement timeout on `max_execution_time` for non-`SELECT`: documented, conformance records it"), the pinned version, and the crate-graph change (`saveslot-pg` → `saveslot-mysql` → `saveslot-core`, `saveslot-model`, `saveslot-net`).
- [ ] **Step 2: Checkpoint.** Show the owner the ADR and the results table and wait for approval of the pick and the new dependency before Task 5 onward. The tasks below hold for either driver; only `saveslot-mysql`'s internals change.

### Task 4: ADR-083 and the pure core pieces

**Files:**
- Create: `docs/decisions/ADR-083-mysql-and-mariadb-dialects.md`
- Modify: `crates/saveslot-core/src/engine.rs`, `crates/saveslot-core/src/dialect.rs`, `crates/saveslot-core/src/profile.rs`, `crates/saveslot-core/src/model.rs` (`ServerInfo`)
- Test: unit tests in the same files

**Interfaces:**
- Produces in `saveslot-core`:
  - `Capabilities::{IMPLICIT_COMMIT_DDL, AUTO_INCREMENT, LOAD_DATA_LOCAL, EVENTS, MYSQL_CLIENT_TOOLS}` (new bits after the current highest, `1 << 45`), and non-`NONE` capability sets for `EngineKind::MySql` and `MariaDb` (`MariaDb` adds `RETURNING`; neither has `TRANSACTIONAL_DDL`).
  - `pub struct MySqlServerInfo { pub flavor: MySqlFlavor, pub sql_mode: String, pub lower_case_table_names: u8, pub character_set_server: String }` with `MySqlFlavor::{MySql, MariaDb}`, held as `ServerInfo.mysql: Option<MySqlServerInfo>`.
  - `MySqlDialect` and `MariaDbDialect` implementing `Dialect`: backtick `quote_ident` (doubling backticks, or `"` under `ANSI_QUOTES`), `literal` honouring `NO_BACKSLASH_ESCAPES`, `typed_param(n, ty) -> "CAST(? AS <ty>)"`, `read_only_session_sql() -> Some("SET SESSION TRANSACTION READ ONLY")`, `explain_sql`; `dialect_for` returns them instead of the PostgreSQL dialect.
  - `pub fn flavor_from_version(version_string: &str) -> MySqlFlavor` (MariaDB when the string contains `MariaDB`, case-insensitive).
  - `ConnectionProfile::from_url` accepts `mysql://` and `mariadb://` (default port 3306, percent-decoded user and password).
  - `pub fn ordered_positional(sql_params: &[usize]) -> Result<(), CoreError>`: ok only when placeholders appear as `1, 2, 3, …` in textual order, once each.

- [ ] **Step 1: Write failing tests** with these names and assertions: `mysql_url_parses_user_password_and_default_port`, `mariadb_url_with_encoded_password_roundtrips` (`p%40ss%3Aword` ↔ `p@ss:word`), `mysql_capabilities_have_no_transactional_ddl_and_mariadb_has_returning`, `flavor_comes_from_the_version_string_not_the_scheme` (`"11.8.2-MariaDB-ubu2404"` → `MariaDb`, `"8.4.3"` → `MySql`), `quote_ident_doubles_backticks`, `literal_escapes_backslash_unless_no_backslash_escapes`, `literal_roundtrips_quotes_and_backslashes_in_every_mode` (property test over arbitrary UTF-8, comparing against a small reference unescaper written in the test), `positional_params_must_be_in_order_and_unique`.
- [ ] **Step 2: Run** `cargo test -p saveslot-core mysql` — Expected: FAIL (items not defined).
- [ ] **Step 3: Implement** the interfaces above; `typed_param` ignores `n` and the planners' numbering is checked by `ordered_positional`; remove the "Planned; no driver yet" doc comments.
- [ ] **Step 4: Fix the existing test** `capabilities_separate_the_engines` that asserts `MySql` is `NONE`, and the `from_url("mysql://x@y/z").is_err()` test; write ADR-083 (dialect flags, `ServerInfo` fields, capabilities, the database-as-schema mapping, the positional-parameter rule).
- [ ] **Step 5: Run** `cargo test -p saveslot-core` — Expected: PASS. CHANGELOG `### Internal`.

### Task 5: Spike S23 — text formats

**Files:**
- Create: `crates/saveslot-conformance/tests/fixtures/mysql_text/<version>.json` (one per supported version), `crates/saveslot-conformance/tests/mysql_text_formats.rs`
- Modify: `docs/decisions/spikes.md` (S23 section)

**Interfaces:**
- Consumes: Task 4's profile parsing; the spike uses the chosen driver through a throwaway helper in `spikes/mysql-driver`, not product code.
- Produces: a table in `spikes.md` of type → text form → display/edit/cast decision, for `BIT`, `YEAR`, `SET`, `ENUM`, `JSON` (both flavours), spatial, `DECIMAL(65,30)`, zero dates, fractional seconds, `TIME` beyond 24 h, `BINARY`/`BLOB`, unsigned limits, generated and invisible columns.

- [ ] **Step 1: Collect** the text of each value on MySQL 8.0/8.4/latest and MariaDB 10.11/11.8 under `SET NAMES utf8mb4`, `time_zone='+00:00'` and the server's own `sql_mode`; write the JSON fixtures.
- [ ] **Step 2: Write `mysql_text_formats.rs`** (skips when no server) asserting that each fixture value still equals what the live server returns (`phase16_text_*` table, dropped after). Run with the four URLs set — Expected: PASS on every server reached.
- [ ] **Step 3: Write the S23 section** with one decision per type; where `saveslot-core::value` has no category for a type (`SET`, `YEAR`, `BIT`), note which existing category it uses.

---

## Phase 16b: The driver

### Task 6: `saveslot-mysql` — connect, execute, stream, kill

**Files:**
- Create: `crates/saveslot-mysql/Cargo.toml`, `src/lib.rs`, `src/connect.rs`, `src/exec.rs`, `src/error.rs`, `tests/live.rs`
- Modify: root `Cargo.toml` (workspace member dependency, pinned driver version from ADR-082), `scripts/check-deps.sh` (add the crate to the GPUI checks), `CLAUDE.md` (crate graph line), `CHANGELOG.md`

**Interfaces:**
- Consumes: `ConnectionProfile`, `Secret`, `ServerInfo`, `MySqlServerInfo`, `flavor_from_version`, `Capabilities` (Task 4).
- Produces in `saveslot-mysql`:
  - `pub struct Connection` with `pub async fn connect(profile: &ConnectionProfile, password: Option<Secret>) -> Result<Connection, MySqlError>`; `pub fn info(&self) -> &ServerInfo`; `pub fn connection_id(&self) -> u64`.
  - `pub async fn query(&mut self, sql: &str) -> Result<ResultSet, MySqlError>` returning every result set of a multi-statement text, columns with `origin: Option<(String, String)>` and values as `Option<String>`.
  - `pub fn stream<'a>(&'a mut self, sql: &str, batch_rows: usize) -> impl Stream<Item = Result<Batch, MySqlError>> + 'a`, bounded memory.
  - `pub async fn kill_query(profile: &ConnectionProfile, password: Option<Secret>, connection_id: u64) -> Result<(), MySqlError>` (opens its own side connection).
  - `pub enum MySqlError { Connect{kind, details}, Server{code: u16, sqlstate: String, message: String}, Cancelled, ReadOnlyNotApplied, … }` and `impl From<MySqlError> for CoreError`.
- Session init, in this order and failing the connect on any error: `SET NAMES utf8mb4`; `SET time_zone = '+00:00'`; read `@@version`, `@@sql_mode`, `@@lower_case_table_names`, `@@character_set_server`; for read-only profiles `SET SESSION TRANSACTION READ ONLY`; statement timeout through `max_execution_time` (MySQL, ms) or `max_statement_time` (MariaDB, s).

- [ ] **Step 1: Write failing live tests** (skip when no server): `connect_reports_flavor_and_sql_mode`, `a_mysql_scheme_url_to_a_mariadb_server_reports_mariadb`, `read_only_profile_refuses_a_write_before_it_runs` (error code 1792), `read_only_failure_fails_the_connect` (a unit test of `init_session(exec: &mut dyn InitExec, profile) -> Result<MySqlServerInfo, MySqlError>` with a fake executor that rejects `SET SESSION TRANSACTION READ ONLY`; expects `ReadOnlyNotApplied`, and that the statements before it ran in the order listed above), `multi_statement_returns_every_result_set`, `column_origin_names_table_and_column`, `stream_one_million_rows_stays_bounded` (peak RSS delta under 50 MB), `kill_query_stops_sleep_within_a_second`, `kill_query_with_a_stale_connection_id_changes_nothing` (run `SELECT SLEEP(2)` on connection B, kill the id of a closed connection A, B finishes normally).
- [ ] **Step 2: Run** `cargo test -p saveslot-mysql --test live` with the URLs set — Expected: FAIL (crate empty).
- [ ] **Step 3: Implement** the interfaces over the chosen driver, on the caller's tokio runtime. Connections through a proxy take the stream from `saveslot-net` (the profile's transport), used again for `kill_query`.
- [ ] **Step 4: Run** the tests — Expected: PASS on both flavours; a gap from ADR-082 appears as an explicit skip with the ADR number.
- [ ] **Step 5: `./scripts/check-deps.sh` and `cargo clippy -p saveslot-mysql --all-targets -- -D warnings`** — Expected: clean.

### Task 7: Error positions and quoting under `sql_mode`

**Files:**
- Create: `crates/saveslot-core/src/mysql_error.rs`
- Modify: `crates/saveslot-core/src/lib.rs`, `crates/saveslot-mysql/src/error.rs`
- Test: unit and property tests in `mysql_error.rs`; `crates/saveslot-mysql/tests/live.rs`

**Interfaces:**
- Consumes: `MySqlError::Server` (Task 6).
- Produces: `pub fn error_position(message: &str, statement: &str) -> Option<usize>` — byte offset into `statement` of the `near '…' at line N` fragment, always on a UTF-8 boundary; `None` when the message has no fragment.

- [ ] **Step 1: Failing tests:** `position_of_near_fragment_on_line_one`, `position_on_a_later_line`, `position_with_multibyte_text_is_on_a_char_boundary` (property test over arbitrary UTF-8 statements), `no_fragment_gives_none`; live `literal_with_every_special_character_roundtrips_in_each_sql_mode` (`SET SESSION sql_mode` to default, `ANSI_QUOTES`, `NO_BACKSLASH_ESCAPES`, both; insert through the dialect's `literal` and read back equal).
- [ ] **Step 2: Run** `cargo test -p saveslot-core mysql_error` — Expected: FAIL.
- [ ] **Step 3: Implement** `error_position` with the fragment searched from the line's start offset; map `MySqlError::Server` into `DbError` with code, SQLSTATE and the position.
- [ ] **Step 4: Run** unit tests, then the live quoting test — Expected: PASS.

### Task 8: Dispatch from `saveslot-pg` and the actor

**Files:**
- Create: `crates/saveslot-pg/src/session/mysql.rs`
- Modify: `crates/saveslot-pg/src/session.rs` (`Command::MySql(MySqlJob)`, `Canceller::MySql`, the `connect_untracked` branch next to the SQLite one), `crates/saveslot-pg/Cargo.toml`, `crates/saveslot-pg/src/lib.rs`, `CLAUDE.md`

**Interfaces:**
- Consumes: `saveslot_mysql::{Connection, kill_query}` (Task 6).
- Produces: `SessionHandle::connect` works for `EngineKind::MySql`/`MariaDb`; `pub(crate) type MySqlJob = Box<dyn FnOnce(&mut saveslot_mysql::Connection) -> BoxFuture + Send>` for engine-specific work (introspection in Tasks 13–14); cancel through `cancel_until_idle` uses `kill_query` with the id captured at connect.

- [ ] **Step 1: Failing tests** in `crates/saveslot-pg/tests` (skip when unset): `mysql_session_runs_exec_and_params`, `mysql_session_streams_batches`, `cancel_until_idle_stops_a_running_sleep`, `cancel_when_idle_returns_immediately_and_kills_nothing`.
- [ ] **Step 2: Run** `cargo test -p saveslot-pg mysql_session` — Expected: FAIL.
- [ ] **Step 3: Implement the third actor** modelled on `session/sqlite.rs`: `connect_mysql(profile, password)`, a `serve` loop over `Command` handling `Exec`, `Params` (rejects a plan failing `ordered_positional`), `Stream`, `Load` (batched `INSERT` only for now), `Close`; commands MySQL does not support reply with a typed `CoreError::Unsupported`, never panic.
- [ ] **Step 4: Run** the tests — Expected: PASS. Run `./scripts/check-deps.sh` — Expected: clean (the arrow `saveslot-pg → saveslot-mysql` is now in CLAUDE.md's graph).

### Task 9: Conformance on MySQL and MariaDB

**Files:**
- Modify: `crates/saveslot-conformance/src/lib.rs` (`targets()` adds the four variables), `crates/saveslot-conformance/Cargo.toml`, tests that need a stated skip

- [ ] **Step 1: Extend `targets()`** with `("SAVESLOT_TEST_MYSQL_URL", EngineKind::MySql)` and `("SAVESLOT_TEST_MARIADB_URL", EngineKind::MariaDb)`; TLS URLs stay for Task 11.
- [ ] **Step 2: Run** `cargo test -p saveslot-conformance --test conformance` with both URLs set. Expected: failures list what MySQL cannot yet do.
- [ ] **Step 3: For each failure** either fix it in this phase (connection, execution, streaming, cancel belong here) or add a skip stating the reason and the owning subphase where it happens (`// SKIP MySQL: introspection arrives in 16d`). No silent skips.
- [ ] **Step 4: Run** the same command — Expected: PASS with every skip printed.

---

## Phase 16c: Connection features

### Task 10: `~/.my.cnf` as an auth source

**Files:**
- Create: `crates/saveslot-core/src/my_cnf.rs`
- Modify: `crates/saveslot-core/src/lib.rs`, `crates/saveslot-store/src/auth_source.rs`

**Interfaces:**
- Produces: `pub struct MyCnf { pub user: Option<String>, pub password: Option<String>, pub host: Option<String>, pub port: Option<u16>, pub socket: Option<String>, pub ignored: Vec<String> }`; `pub fn parse_my_cnf(files: &dyn Fn(&Path) -> Option<String>, start: &Path) -> MyCnf` reading `[client]`, `[mysql]` and `[mariadb]` (later sections win), following `!include` and `!includedir` to depth 5 and refusing cycles; `AuthSource::MyCnf` in `saveslot-store`, ranked after the keychain.

- [ ] **Step 1: Failing tests:** `client_section_gives_user_and_password`, `quoted_values_and_inline_comments`, `later_sections_override_earlier`, `include_cycle_stops`, `include_depth_over_five_is_ignored`, `unknown_options_are_listed_not_used`, `password_never_appears_in_debug_output`, `keychain_beats_my_cnf`.
- [ ] **Step 2: Run** `cargo test -p saveslot-core my_cnf` — Expected: FAIL; **Step 3:** implement; **Step 4:** run — Expected: PASS.

### Task 11: TLS, auth plugins, proxies, sockets

**Files:**
- Modify: `crates/saveslot-mysql/src/connect.rs`, `crates/saveslot-conformance/src/lib.rs` (TLS targets), `crates/saveslot-mysql/tests/live.rs`

**Interfaces:**
- Consumes: Task 1's TLS servers; `TlsMode` and the profile's CA/client-certificate settings; `saveslot-net` SOCKS5/HTTP test proxy (`saveslot-net::testing`).
- Produces: `TlsState` filled into `ServerInfo`; socket path honoured from the profile (`ConnectionProfile.host` as a path when `LOCAL_FILE`).

- [ ] **Step 1: Failing live tests:** `verify_full_passes_with_the_test_ca`, `verify_full_rejects_a_wrong_host_name`, `weaker_modes_need_the_explicit_setting`, `caching_sha2_password_without_tls_is_refused_unless_allowed`, `ed25519_connects_to_mariadb`, `native_password_connects`, `session_and_cancel_work_through_the_socks5_proxy`, `socket_file_connects_on_linux`.
- [ ] **Step 2: Run** with the TLS URLs set — Expected: FAIL; **Step 3:** implement TLS mapping through rustls with the same verification rules as PostgreSQL, auth-plugin failures that name the plugin, proxy dialling for the session and `kill_query`; **Step 4:** run — Expected: PASS.

### Task 12: Connection form by capability

**Files:**
- Modify: `crates/saveslot-app/src/connection_form.rs`, `crates/saveslot-app/src/form_model.rs`; test in `crates/saveslot-app/src/connection_manager.rs`'s existing UI test module

- [ ] **Step 1: Failing UI tests:** `mysql_form_offers_host_port_and_tls_but_no_file_field`, `socket_field_shows_only_when_local_file_capability_is_set`, `my_cnf_password_source_is_listed_for_mysql_and_mariadb`.
- [ ] **Step 2: Run** `cargo test -p saveslot-app connection_form` — Expected: FAIL; **Step 3:** add the engine choice and engine fields (engine kinds may appear in these two files only, per `check-deps.sh`); **Step 4:** run — Expected: PASS.

---

## Phase 16d: Object model and introspection

### Task 13: Model kinds and the schema mapping

**Files:**
- Modify: `crates/saveslot-model/src/` (event kind, table options, column flags, codec version per ADR-019)
- Test: codec round-trip and old-version tests in the existing model test module

**Interfaces:**
- Produces: `ObjectKind::Event` with `EventInfo { schedule: String, status: String, definer: String }`; `TableInfo.mysql: Option<MySqlTableOptions { engine, row_format, charset, collation, auto_increment: Option<u64> }>`; `ColumnInfo` flags `generated: Option<GeneratedKind>`, `invisible: bool`, `unsigned: bool`; codec version bumped with a decode test for the previous version.

- [ ] **Step 1: Failing tests:** `event_roundtrips_through_the_codec`, `previous_codec_version_still_decodes`, `mysql_table_options_roundtrip`, `system_schemas_are_grouped_for_mysql`. **Step 2:** run `cargo test -p saveslot-model` — Expected: FAIL. **Step 3:** implement. **Step 4:** run — Expected: PASS.

### Task 14: Introspection — tables, columns, indexes, keys, checks

**Files:**
- Create: `crates/saveslot-mysql/src/introspect.rs`, `crates/saveslot-mysql/src/queries/*.sql`
- Modify: `crates/saveslot-pg/src/session/mysql.rs` (the `load_model` entry through `MySqlJob`)
- Test: `crates/saveslot-conformance/tests/model_mysql.rs`

**Interfaces:**
- Produces: `pub async fn load_schema(conn: &mut Connection, schema: &str) -> Result<SchemaModel, MySqlError>` (the model of one MySQL "database", shown as a schema under the one database node). Queries select columns by alias in lower case (MySQL 8 returns `information_schema` column names upper-case).

- [ ] **Step 1: Failing tests** against a fixture schema created by the test (`phase16_model`): `tables_carry_engine_charset_and_auto_increment`, `columns_report_generated_invisible_unsigned_and_enum_labels`, `indexes_include_fulltext_spatial_functional_and_prefix_lengths`, `foreign_keys_and_check_constraints_are_read` (checks skipped with a stated reason on MySQL below 8.0.16), `invisible_columns_skipped_on_versions_without_them`.
- [ ] **Step 2: Run** `cargo test -p saveslot-conformance --test model_mysql` — Expected: FAIL; **Step 3:** implement; **Step 4:** run on both flavours — Expected: PASS.

### Task 15: Introspection — views, routines, triggers, events, sources, users

**Files:**
- Modify: `crates/saveslot-mysql/src/introspect.rs`, `crates/saveslot-conformance/tests/model_mysql.rs`

- [ ] **Step 1: Failing tests:** `view_source_comes_from_show_create_view`, `routine_triggers_and_events_are_listed_with_sources`, `users_and_roles_are_listed_when_privileged_and_skipped_with_a_note_otherwise`, `sources_with_delimiter_text_roundtrip`.
- [ ] **Step 2: Run** — Expected: FAIL; **Step 3:** implement with `SHOW CREATE …` for sources; **Step 4:** run — Expected: PASS.

### Task 16: Fingerprints and `TableDescription`

**Files:**
- Create: `crates/saveslot-mysql/src/fingerprint.rs`, `crates/saveslot-mysql/src/describe.rs`
- Test: the Phase 10 fingerprint harness (`crates/saveslot-conformance/tests/fingerprint.rs`) extended with the two engines; `crates/saveslot-conformance/tests/model_mysql.rs`

**Interfaces:**
- Produces: `pub async fn fingerprint(conn: &mut Connection, schema: &str) -> Result<u64, MySqlError>` from `tables.update_time`/`create_time`, object counts per kind and routine `last_altered`; `pub async fn describe(conn: &mut Connection, schema: &str, table: &str) -> Result<TableDescription, MySqlError>` choosing the primary key, else the first non-null unique key, else read-only (ADR-009).

- [ ] **Step 1: Failing tests:** the harness's every mutation (add column, drop index, rename table, change a view, change a routine, change a trigger, change an event, change a comment) changes the fingerprint (zero false negatives); `describe_prefers_primary_key_then_unique_key_then_read_only`; `describe_marks_generated_and_auto_increment_columns_non_editable_where_the_model_says`.
- [ ] **Step 2: Run** — Expected: FAIL; **Step 3:** implement; where `update_time` is NULL (InnoDB) add the fallback counts and a test that a column change still moves the fingerprint; **Step 4:** run on both flavours — Expected: PASS.

### Task 17: Ten-thousand-table fixture and finish

**Files:**
- Create: `crates/saveslot-conformance/tests/model_mysql_perf.rs`
- Modify: `docs/user/connections.md`, `docs/user/mysql-mariadb.md`, the four phase docs' status lines, `CHANGELOG.md`

- [ ] **Step 1: Test** `ten_thousand_tables_load_within_the_phase_10_budget` (generate `phase16_big_*` tables, load the model, assert the budget the existing PostgreSQL perf test uses, drop the tables). Run — Expected: PASS or a measured number recorded in the 16d status line.
- [ ] **Step 2: User docs:** MySQL and MariaDB profiles, TLS, sockets, `~/.my.cnf`, which objects appear and how databases map to schemas.
- [ ] **Step 3: Status lines** in 16a–16d state what is done and what is not (conformance skips carried to later subphases), without marking a phase complete.
- [ ] **Step 4: One full verification run:** `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `./scripts/check-deps.sh`, `cargo test --workspace` with every `SAVESLOT_TEST_*` variable set, once. Report failures and anything not seen in a real window (the connection form was exercised by UI tests only).
- [ ] **Step 5: CHANGELOG check:** the diff contains `CHANGELOG.md` entries for every task (`### Added` for the engines, `### Internal` for the rest).
