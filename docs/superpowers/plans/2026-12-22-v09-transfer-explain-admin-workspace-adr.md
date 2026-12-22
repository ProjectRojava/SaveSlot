# v0.9 transfer, explain, administration and workspace decisions (16i, 16j, 16k, 17a) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Finish Phase 16 (data movement, plans and administration on MySQL and MariaDB) and record the Phase 17a decisions.

**Architecture:** Each feature plugs into the seam that already exists for the other engines: a capability flag plus a dialect or engine branch in `saveslot-core` (pure), a driver path in `saveslot-mysql` served through `saveslot-pg`'s MySQL session actor, and the same UI. No new crates in the product.

**Tech Stack:** Rust 2024, `mysql_async =0.37.1`, GPUI Kit `=0.12.0`, MySQL 8.0/8.4/9, MariaDB 10.11/11.8.

**Spec:** `docs/superpowers/specs/2026-12-22-v09-transfer-explain-admin-workspace-adr-design.md` and the phase docs `docs/phases/v0.9/phase-16i…16k`, `phase-17a`.

## Global Constraints

- UI branches on `Capabilities`, never `EngineKind` (`./scripts/check-deps.sh`); `saveslot-app` never depends on tokio or `saveslot-mysql`.
- Passwords only in a `0600` option or pgpass file deleted when the process ends; never in arguments, the environment, history or logs.
- No `unwrap`/`expect`/`panic!`/failing indexing on server, user or file data; no `#[allow(dead_code)]`; never `unsafe`.
- Test objects are `phase16i_*`, `phase16j_*`, `phase16k_*`; the `saveslot` test user cannot create databases (use `Target::create_private_database`).
- Every task adds its `CHANGELOG.md` line under `## [Unreleased]`. No version 1.x anywhere.
- No commits or pushes (CLAUDE.md): a plan "commit" step is a ledger line.
- Nothing is downloaded or installed without the owner's yes.
- MySQL identifiers are quoted through `Dialect::quote_ident`, literals through `Dialect::literal`; never `saveslot_core::sql::quote_ident` on a path that can reach MySQL or MariaDB.
- Test environment: `source .superpowers/sdd/test-env.sh`.

## Review Focus

- A value with a tab, newline, backslash, `\N` or a NUL byte loaded through `LOAD DATA` arrives byte for byte; a text `NULL` stays text and SQL NULL stays NULL.
- A row the server would silently adjust (truncation, out-of-range) must be reported as a failed row, not loaded changed, on both load paths.
- A table or column name containing a backtick or quote survives export, copy, grants, maintenance and kill statements.
- Explain Analyze of a write to a non-transactional (MyISAM) table cannot be undone: it must be refused or clearly said, never reported as rolled back.
- A user without `PROCESS`/`SELECT` on `performance_schema` sees a note naming the privilege, not an error dialog.

---

### Task 1: MySQL and MariaDB type mapping

**Files:**
- Modify: `crates/saveslot-core/src/type_map.rs`, `docs/type-mapping.md` (generated), `CHANGELOG.md`

**Interfaces:**
- Produces: `map_type(from, to, source)` for all 5×5 engine pairs; `fn lossy_reason(from: EngineKind, to: EngineKind, source: &str) -> Option<&'static str>` (pub) for the copy preview.

- [ ] **Step 1: Failing tests** in `type_map.rs`:

```rust
#[test]
fn mysql_types_keep_their_meaning_on_other_engines() {
    use EngineKind::*;
    let m = |to, s: &str| { let t = map_type(MySql, to, s); (t.name, t.fidelity) };
    assert_eq!(m(Postgres, "int"), ("integer".into(), Fidelity::Exact));
    assert_eq!(m(Postgres, "int unsigned"), ("bigint".into(), Fidelity::Exact));
    assert_eq!(m(Postgres, "bigint unsigned"), ("numeric(20,0)".into(), Fidelity::Exact));
    assert_eq!(m(Postgres, "tinyint(1)"), ("smallint".into(), Fidelity::Exact));
    assert_eq!(m(Postgres, "datetime(6)"), ("timestamp".into(), Fidelity::Exact));
    assert_eq!(m(Postgres, "timestamp"), ("timestamptz".into(), Fidelity::Exact));
    assert_eq!(m(Postgres, "longtext"), ("text".into(), Fidelity::Exact));
    assert_eq!(m(Postgres, "varbinary(16)"), ("bytea".into(), Fidelity::Exact));
    assert_eq!(m(Postgres, "year").1, Fidelity::Approximate);
    assert_eq!(m(Postgres, "set('a','b')").1, Fidelity::Approximate);
    assert_eq!(m(Sqlite, "int"), ("integer".into(), Fidelity::Exact));
}

#[test]
fn other_engines_types_get_mysql_spellings() {
    use EngineKind::*;
    let m = |s: &str| map_type(Postgres, MySql, s).name;
    assert_eq!(m("boolean"), "tinyint(1)");
    assert_eq!(m("integer"), "int");
    assert_eq!(m("text"), "longtext");
    assert_eq!(m("bytea"), "longblob");
    assert_eq!(m("timestamp without time zone"), "datetime(6)");
    assert_eq!(m("timestamp with time zone"), "datetime(6)");
    assert_eq!(m("uuid"), "char(36)");
    assert_eq!(m("jsonb"), "json");
    assert_eq!(m("character varying(20)"), "varchar(20)");
    assert_eq!(m("numeric"), "decimal(65,30)");
    assert_eq!(map_type(MariaDb, MySql, "uuid").name, "char(36)");
    assert_eq!(map_type(Postgres, MariaDb, "uuid").name, "uuid");
}

#[test]
fn lossy_pairs_say_why() {
    use EngineKind::*;
    assert!(lossy_reason(MySql, Postgres, "set('a')").is_some());
    assert!(lossy_reason(MySql, Postgres, "datetime").is_some_and(|r| r.contains("zero date")));
    assert!(lossy_reason(Postgres, MySql, "timestamp with time zone").is_some_and(|r| r.contains("zone")));
    assert_eq!(lossy_reason(MySql, Postgres, "int"), None);
}
```

- [ ] **Step 2:** `cargo test -p saveslot-core type_map` → FAIL.
- [ ] **Step 3:** Add `Canon::{UInt8, Year, Set, Enum, Bit, Geometry}` as needed (unsigned smaller integers widen to the next signed type, `bigint unsigned` to `Numeric("20,0")`), parse MySQL spellings only when `from` is MySQL/MariaDB, render MySQL/MariaDB names. Add MySQL and MariaDB to the test's `ENGINES` and `SOURCES`, then `SAVESLOT_BLESS=1`.
- [ ] **Step 4:** `cargo test -p saveslot-core type_map` → PASS. CHANGELOG `Added`.

### Task 2: Bulk load into MySQL and MariaDB (batched INSERT)

**Files:**
- Modify: `crates/saveslot-core/src/load.rs`, `crates/saveslot-core/src/dialect.rs` (only if `typed_param` needs it), `crates/saveslot-pg/src/session/mysql.rs`, `crates/saveslot-conformance/tests/load.rs`
- Create: `crates/saveslot-mysql/src/load.rs`; Modify: `saveslot-mysql/src/lib.rs`

**Interfaces:**
- Consumes: `LoadSpec`, `LoadMsg`, `BatchReport` (saveslot-core/saveslot-pg).
- Produces: `saveslot_core::load::insert_sql(d, t, rows)` and `truncate_sql`/`create_table_sql(d, t)` quoting through `d`; `create_table_sql` gains `d: &dyn Dialect`. `saveslot_mysql::load::Loading` — `async fn start(conn: &mut Connection, spec: &LoadSpec) -> Result<Loading, CoreError>`, `async fn batch(&mut self, conn, rows: &[Vec<Cell>], stop_at_first: bool) -> Result<BatchReport, CoreError>`, `async fn finish(self, conn) -> Result<u64, CoreError>`, `async fn abort(self, conn)`.

Semantics: `START TRANSACTION`; `setup_sql` containing DDL runs *before* the transaction (DDL commits implicitly) and, when the load then fails or is abandoned, the table this load created is dropped again (never one that existed before). `truncate` uses `DELETE FROM` (transactional), not `TRUNCATE`. `SET SESSION sql_mode` gains `STRICT_ALL_TABLES` for the load so nothing is silently adjusted. A failed batch rolls back to a savepoint and is retried row by row.

- [ ] **Step 1: Failing tests.** Unit in `load.rs`: `insert_sql` for MySQL dialect yields ``INSERT INTO `db`.`t` (`a``b`) VALUES ($1)``. Remove `SKIP_MYSQL` from `tests/load.rs`; add `a_value_the_server_would_truncate_is_a_failed_row_not_a_changed_one` (table `phase16i_strict (id int primary key, v varchar(3))`, rows `(1,"abc"), (2,"abcd")` → loaded 1, failed index 1, sqlstate `22001`) and `a_failed_load_into_a_new_table_leaves_no_table` (MySQL family only).
- [ ] **Step 2:** run `cargo test -p saveslot-conformance --test load` → FAIL (`loading rows is not available`).
- [ ] **Step 3:** Implement; wire `Command::Load` in the actor: it receives `LoadMsg`s inside the actor loop as `saveslot-pg::load::run_load` does.
- [ ] **Step 4:** → PASS on MySQL and MariaDB.

### Task 3: `LOAD DATA LOCAL INFILE` when the server allows it

**Files:**
- Modify: `crates/saveslot-core/src/{engine.rs, load.rs}`, `crates/saveslot-mysql/src/{load.rs, connect.rs}`, `crates/saveslot-app/src/import_dialog.rs`

**Interfaces:**
- Produces: `Capabilities::LOCAL_INFILE` (bit 59), added at connect when `SELECT @@local_infile` is `1`; `LoadPath::LocalInfile`; `pub fn infile_rows(rows: &[Vec<Cell>], out: &mut Vec<u8>)` and `pub fn load_data_sql(d, t) -> Result<String, CoreError>` in `saveslot-core::load`.

The data is handed to the driver with `Conn::set_infile_handler` for that one statement; no global handler and no file name the server can choose. `CHARACTER SET utf8mb4`, fields tab-separated, `\N` for NULL, `\\`, `\t`, `\n`, `\r`, `\0` escaped; binary columns load through `SET col = UNHEX(@v)` for `\x…` text. Because `LOCAL` turns errors into warnings even in strict mode, after each `LOAD DATA` read `SHOW WARNINGS`/affected rows: if fewer rows were inserted than sent or any warning was raised, roll back to the savepoint and redo the batch with row-by-row `INSERT` (which reports the bad rows).

- [ ] **Step 1: Failing tests.** Unit: `infile_rows` escaping (`[text "a\tb\\N", NULL, text ""]` → `a\\tb\\\\N\t\\N\t\n`). Integration (MySQL family, server with `local_infile` turned on by root for the test and restored): the Review Focus values round-trip byte for byte; the truncation and duplicate-key rows are failed rows.
- [ ] **Step 2:** FAIL. **Step 3:** Implement; the import dialog shows "Fast load (LOAD DATA) is off on this server; rows are sent in batches." when `LOCAL_INFILE` is absent and `IMPLICIT_COMMIT_DDL` (only the MySQL family) is present.
- [ ] **Step 4:** PASS.

### Task 4: Export, import, copy and test data on MySQL and MariaDB

**Files:**
- Modify: `crates/saveslot-transfer/src/{format/sql.rs, generate.rs, import.rs, copy.rs}`, `crates/saveslot-core/src/{table_copy.rs, extract.rs, test_data.rs}`, `crates/saveslot-app/src/{copy_dialog.rs, export_dialog.rs}` as needed
- Test: remove the MySQL skips in `saveslot-transfer/tests/{export_formats, import_roundtrip, copy_matrix, test_data}.rs`
- Create: `crates/saveslot-core/src/row_compare.rs`

**Interfaces:**
- Produces: `pub fn compare_rows<I>(a: I, b: I, key_len: usize) -> RowCompare` (pure: two key-sorted row streams → `{only_left, only_right, different}` counts plus first 10 differences), for targets without `EXCEPT`; `table_copy` and SQL export quote by the target's dialect; SQL upsert for MySQL is `INSERT … ON DUPLICATE KEY UPDATE`.

- [ ] **Step 1: Failing tests.** `compare_rows` unit tests (equal; missing key on each side; same key different value). `format/sql.rs`: MySQL target writes backticks and `ON DUPLICATE KEY UPDATE`; a name with a backtick is doubled. `copy_matrix`: add MySQL/MariaDB to the pairs, at least PG → MySQL and MySQL → SQLite, comparing with `compare_rows`.
- [ ] **Step 2:** FAIL. **Step 3:** Implement. **Step 4:** `cargo test -p saveslot-transfer` PASS.

### Task 5: Script runner in MySQL's form

**Files:**
- Modify: `crates/saveslot-core/src/script.rs`, `crates/saveslot-transfer/src/script.rs`, `saveslot-app/src/script_dialog.rs`; test `saveslot-transfer/tests/script_run.rs`

`DELIMITER` is honoured by the splitter for the MySQL dialect; a single transaction on a script with DDL is stated as impossible: with `single_transaction`, a statement that commits implicitly fails the run before it starts, naming the statement and line. Savepoint behaviour otherwise as for PostgreSQL (MySQL does not abort the transaction on error).

- [ ] **Step 1:** Failing tests: a `DELIMITER //` trigger script runs; `single_transaction` with `CREATE TABLE` in it is refused with nothing run; a failing statement under single transaction rolls everything back. **Step 2:** FAIL. **Step 3:** Implement. **Step 4:** PASS.

### Task 6: Dump and restore with `mysqldump`/`mysql` and `mariadb-dump`/`mariadb`

**Files:**
- Create: `crates/saveslot-core/src/mysql_tools.rs`, `scripts/test-mysql-tools/{mysqldump,mysql,mariadb-dump,mariadb}` (test wrappers running the local database images with `docker run --rm -i --network host`)
- Modify: `crates/saveslot-pg/src/tools.rs`, `crates/saveslot-app/src/dump_dialog.rs`, `crates/saveslot-store` settings (tool folder, if the PG one cannot be shared)
- Test: `crates/saveslot-conformance/tests/dump_restore_mysql.rs`

**Interfaces:**
- Produces: `MyTool {Dump, Client}`; `file_name(flavor, windows)`; `parse_version`; `choose`; `pub fn option_file(user, password: Option<&str>) -> String` (`[client]` with quoted, escaped values); `dump_args(&MyDumpOptions, database) -> Result<Vec<String>, CoreError>` with `--defaults-extra-file=<file>` **first**, `--single-transaction`, `--routines`, `--triggers`, `--events`, `--no-create-info`, `--no-data`; `restore_args(database)`.
- Consumes: `ToolCommand`, `run_tool` (extended so `prepare` writes the option file and proxy forwarder for MySQL-family profiles and clears `MYSQL_PWD`, `MYSQL_HOST`, `MYSQL_TCP_PORT`, `MYSQL_UNIX_PORT`).

- [ ] **Step 1: Failing tests.** Unit: `option_file` escaping of `"`, `\`, newline; `dump_args` order and flags; refusal of an extra argument carrying `--password`/`-p`. Integration: dump then restore of `phase16i_dump_*` (table, view, routine, trigger) into a private database on each engine; the password is absent from `/proc/<pid>/cmdline` and `environ`; the option file is gone afterwards.
- [ ] **Step 2:** FAIL. **Step 3:** Implement; dialog gated on `MYSQL_CLIENT_TOOLS`. **Step 4:** PASS with `SAVESLOT_TEST_MYSQL_BIN=scripts/test-mysql-tools`.
- [ ] **Step 5:** ADR-085 is reserved for 17a, so record 16i decisions as ADR-086; docs `docs/user/{importing,exporting,copying,dump-restore}.md`; CHANGELOG.

### Task 7: Explain requests and plan parsers

**Files:**
- Modify: `crates/saveslot-core/src/plan/{run.rs, parse.rs, mod.rs, advice.rs, tests.rs}`, `crates/saveslot-app/src/query_tab/plan.rs`
- Create: `crates/saveslot-core/src/plan/mysql.rs`, fixtures `crates/saveslot-core/src/plan/fixtures/{mysql80,mysql84,mysql9,mariadb1011,mariadb118}/*`, `crates/saveslot-conformance/tests/explain_mysql.rs`

**Interfaces:**
- Produces: `explain_request` MySQL: `EXPLAIN FORMAT=JSON` / `EXPLAIN ANALYZE`; MariaDB: `EXPLAIN FORMAT=JSON` / `ANALYZE FORMAT=JSON`; `explain_request` takes `server_version: &str` and refuses MySQL analyze below 8.0.18; `pub fn parse_mysql_json(raw, engine) -> Plan`, `pub fn parse_mysql_tree(raw) -> Plan`; `parse_rows` picks by first non-blank character (`{` → JSON, `->` → tree).

Safety: analyze of a write wraps as for PostgreSQL; `Ddl`, `Truncate`, `Drop` and unrecognised stay refused; a write whose target table's storage engine is not transactional is refused (the app asks the session for the engine of the written tables; unknown counts as not transactional). MySQL refuses `EXPLAIN ANALYZE` for `INSERT`/`UPDATE`/`DELETE` single-table forms; report the server's reason and still undo the wrapping.

- [ ] **Step 1:** Capture fixtures from all five servers (a join, a filtered scan, a subquery, an aggregate with sort) with a throwaway script, commit the raw outputs as fixtures.
- [ ] **Step 2:** Failing tests: each fixture parses to a root with at least one relation-bearing node; analyzed fixtures carry actual rows and ms; a property test mutating fixtures never panics; `explain_request` cases; advice finds `seq-scan-large` on a full scan of 50 000 rows and `spill-to-disk`/filesort on `using_filesort`.
- [ ] **Step 3:** FAIL → implement → PASS.
- [ ] **Step 4:** Integration: Explain Analyze of an `UPDATE` leaves `CHECKSUM TABLE` unchanged, outside and inside an open transaction, on both engines; a MyISAM target is refused.
- [ ] **Step 5:** `docs/user/query-performance.md`, CHANGELOG.

### Task 8: Activity, kill, locks, settings and top statements

**Files:**
- Create: `crates/saveslot-pg/src/admin_mysql.rs`, `crates/saveslot-conformance/tests/admin_mysql.rs`
- Modify: `crates/saveslot-pg/src/admin.rs` (dispatch), `crates/saveslot-model/src/admin.rs` (`Needs::{Process, PerformanceSchema, ConnectionAdmin}`, `PerformanceSchemaOff`), `crates/saveslot-core/src/engine.rs` (`ACTIVITY | CANCEL_SESSIONS | LOCKS | SERVER_SETTINGS | STATEMENT_STATS` for the family), `saveslot-app/src/admin_tab.rs`

Activity reads `information_schema.PROCESSLIST` (both engines; one path), ids are connection ids; own sessions are marked by `performance_schema.session_connect_attrs.program_name = 'SaveSlot'` when readable, else by this session's and SaveSlot's known ids. Cancel = `KILL QUERY <id>`, terminate = `KILL CONNECTION <id>`; the id is parsed as `u64` before it reaches SQL. Locks: MySQL `performance_schema.data_lock_waits` joined to `threads`; MariaDB `information_schema.INNODB_LOCK_WAITS` joined to `INNODB_TRX`. Settings: `SHOW GLOBAL VARIABLES` + `SHOW SESSION VARIABLES`, changed where `performance_schema.variables_info.variable_source <> 'COMPILED'` (MySQL) or `information_schema.SYSTEM_VARIABLES.GLOBAL_VALUE_ORIGIN <> 'COMPILE-TIME'` (MariaDB). Top statements: `events_statements_summary_by_digest`; when `@@performance_schema = 0`, `needs = PerformanceSchemaOff` with how to enable it. Explaining a digest (which has `?` placeholders) is refused with the reason.

- [ ] **Step 1:** Failing tests: two sessions, one holding a row lock and one blocked; activity lists both; `list_blocking` names holder and waiter; `signal_session(holder, true)` unblocks the waiter; settings include `max_connections`; top statements non-empty or says performance_schema is off; a user without `PROCESS` (created by root) gets `needs` naming `PROCESS`.
- [ ] **Step 2:** FAIL → implement → PASS on MySQL 8.0, 8.4, 9 and MariaDB 10.11, 11.8.
- [ ] **Step 3:** App test: a read-only profile refuses kill; production confirms (existing tests cover the path; add MySQL to the capability assertions). CHANGELOG.

### Task 9: Users, roles and grants

**Files:**
- Create: `crates/saveslot-schema/src/grants_editor/mysql.rs` (or a `mysql` module beside it), `crates/saveslot-schema/src/object_draft/mysql_user.rs`
- Modify: `crates/saveslot-pg/src/admin_mysql.rs` (`list_roles`, `object_grants`, `effective_table_privileges`), `saveslot-app/src/{grants_dialog.rs, object_dialog.rs, admin_tab.rs, sidebar.rs}`, `saveslot-core/src/engine.rs` (`ROLES`; new flag `ACCOUNTS_WITH_HOSTS` bit 60 to shape the user dialog)

**Interfaces:**
- Produces: a role or account is named `user@host` in `RoleInfo::name`; `pub fn account_sql(name: &str) -> Result<String, DraftError>` → `'user'@'host'` (split at the last `@`, host defaults to `%`, quotes and backslashes escaped); grants: ``GRANT SELECT ON `db`.`t` TO 'u'@'h' [WITH GRANT OPTION]``, schema grants ``ON `db`.*``; the privilege columns are `SELECT, INSERT, UPDATE, DELETE, CREATE, DROP, ALTER, INDEX, REFERENCES, TRIGGER` (relation) and those plus `EXECUTE, CREATE VIEW` (schema). No PUBLIC, no default privileges, no sequences, no column text for MySQL family unless `COLUMN_PRIVILEGES`.

`WITH GRANT OPTION` is per object on MySQL, not per privilege: revoking it emits `REVOKE GRANT OPTION ON …`; the matrix shows it per role. Passwords: `CREATE USER … IDENTIFIED BY '<pw>'` / `ALTER USER …` is previewed with the mask and run only over the session, never written to history or logs.

- [ ] **Step 1:** Failing unit tests for `account_sql` (backtick/quote/backslash/`@` in user) and grant statements; integration grants round trip on both engines (`phase16k_*`, a user created by root and dropped); a test asserting the password is absent from the previewed statements and history.
- [ ] **Step 2:** FAIL → implement → PASS.

### Task 10: Table maintenance

**Files:**
- Modify: `crates/saveslot-core/src/maintenance.rs`, `crates/saveslot-app/src/maintenance_dialog.rs`, `engine.rs` (`MAINTENANCE` for the family), `tests/maintenance.rs` (remove skip)

`offered` for a MySQL-family table: `Analyze`, `Optimize`, `Check`, `Repair` (new `Action` variants `Optimize`, `Check`, `Repair`); SQL ``ANALYZE TABLE `s`.`t` `` etc.; all `alone: true` (they commit implicitly). A result row whose `Msg_type` is `error` is a failure even though the statement succeeded. `Repair` on InnoDB reports the server's "doesn't support repair" note.

- [ ] **Step 1:** Failing tests (unit SQL with a backtick name; the conformance run). **Step 2:** FAIL → implement → PASS.

### Task 11: The MySQL guide and administration docs; ADR

- [ ] `docs/user/mysql-mariadb.md` finished (Tier 2 features, versions, every known difference and recorded gap), `docs/user/administration.md`, ADR-087 for 16j/16k decisions (or additions to ADR-075/076), CHANGELOG, parent phase doc untouched (not marked complete).

### Task 12: 17a — spikes S24, S25 and ADR-085

**Files:**
- Create: `docs/decisions/ADR-085-workspaces.md` (status Proposed), `CONTEXT.md`; Modify: `docs/decisions/spikes.md`, `CLAUDE.md` (next free ADR number), `CHANGELOG.md`

- [ ] **S24:** a scratch crate under the session scratchpad with `gix` (try `cargo build --offline` first; if crates are missing, ask the owner before fetching): status, HEAD blob, ignore rules, branch name; time it on a generated 10k-file repository, cold-ish and warm; record numbers, feature set, version, go/no-go. The benchmark's source is kept under `docs/decisions/spikes/s24/`.
- [ ] **S25:** the test images lack `pldbgapi`; installing it needs a download, so ask the owner; without a yes, record "not run" with the exact command and no go/no-go.
- [ ] **ADR-085:** every bullet of phase-17a answered; the code word for the new concept is chosen so it cannot collide with `saveslot-app::workspace`.
