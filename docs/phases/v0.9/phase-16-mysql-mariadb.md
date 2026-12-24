# Phase 16: v0.9 part 1: MySQL and MariaDB

| | |
|---|---|
| **Milestone** | v0.9.0 (ships together with Phase 17) |
| **Depends on** | Phase 11 (dialect interfaces in `saveslot-sql`/`saveslot-lang`); later pieces need Phases 12–15 |
| **Unblocks** | Phase 18 |
| **Size** | L |
| **Roadmap refs** | [§4 Engine tiers](../../roadmap.md#4-engine-support-tiers), [§6.2 Engines and capabilities](../../roadmap.md#62-multiple-engines-drivers-dialects-capabilities), [§13 Q1](../../roadmap.md#13-risks-and-open-questions) |
| **Feature IDs** | Tier 2 engine support for MySQL and MariaDB across all areas listed in roadmap §4 |

## Goal

MySQL and MariaDB reach **Tier 2**: every core feature (connect, explorer, grid and editing, language engine, import/export, schema tooling, explain, roles, activity) works with the same UX as PostgreSQL, gated only by capabilities. This phase can start as soon as Phase 11 lands and run alongside Phases 12–15; each later area is enabled for MySQL/MariaDB as its phase merges.

## Starting point

What v0.8 leaves that this phase builds on:

- Phases 11–15 have all shipped, so every area of this phase is unblocked from the start, not as each phase merges.
- `EngineKind::MySql` and `EngineKind::MariaDb` exist as placeholders with no driver. `saveslot-core::dialect_for` hands both the PostgreSQL dialect, `type_map` maps every MySQL type to `text`, and `ConnectionProfile::from_url` rejects `mysql://`.
- `saveslot-sql::Dialect` has PostgreSQL, CockroachDB and SQLite only; the lexer already has a backtick-quote flag (used by SQLite). `saveslot-lang::allowed` already reads MySQL's inline `ENUM(…)`/`SET(…)` spelling.
- SQLite is served behind `SessionHandle` by dispatch inside `saveslot-pg` (`session.rs`, ADR-018); a MySQL driver crate follows the same pattern, which adds an arrow to the crate graph (CLAUDE.md, `check-deps.sh`).
- `Capabilities` is a `u64` with bits 0–45 in use; ADR-076 added the administration flags.
- Proxies (SOCKS5, HTTP `CONNECT`) exist in `saveslot-net`; SSH tunnels were never built for any engine.
- `pg_dump`/`psql` are run from `saveslot-pg::tools` with a temporary pgpass file (ADR-051); `.pgpass` parsing is in `saveslot-core::pgpass`.
- Plan parsers for PostgreSQL, CockroachDB and SQLite live in `saveslot-core::plan` (15j); explain forms in `plan::explain_request`.
- Test servers in `dev/docker-compose.yml` and CI are PostgreSQL, PostGIS and CockroachDB only.

## In scope

- `saveslot-mysql` driver (MySQL 8.0, 8.4 LTS, latest; MariaDB current LTS releases)
- Dialects for MySQL and MariaDB in `saveslot-core`, `saveslot-sql`, `saveslot-lang`, DDL generator, type mapper, plan parser
- Conformance suite and language corpus for both engines

## Out of scope

- Routine debugging (not planned for Tier 2)
- MySQL-specific features beyond Tier 2 (e.g. Group Replication monitoring, InnoDB cluster admin): after v0.10

## Work breakdown

### 16.1 Decisions and spikes

- [ ] **ADR: driver crate (roadmap Q1).** Evaluate `mysql_async` and `sqlx` (MySQL module) on: text protocol access for arbitrary types, prepared statement metadata (column origin table/column names), streaming large results without buffering, `KILL QUERY` cancel on a side connection, TLS via rustls, auth plugins (`caching_sha2_password`, `mysql_native_password`, `ed25519` for MariaDB), multi-statement and multiple result sets, `LOAD DATA LOCAL INFILE` support. Pick one; record gaps.
- [ ] **Spike S23: text formats.** Collect text output for every MySQL/MariaDB type (incl. `BIT`, `YEAR`, `SET`, `ENUM`, `JSON` (MySQL binary vs MariaDB longtext alias), spatial, `DECIMAL(65,30)`, zero dates) under SaveSlot's session settings (`sql_mode` without `NO_ZERO_DATE` changes, `time_zone`, `character_set_results=utf8mb4`).

### 16.2 Driver

- [ ] Session actor on the shared driver runtime; session init: `SET NAMES utf8mb4`, `SET time_zone`, `SET SESSION sql_mode` (keep the server's mode, record it in `ServerInfo` for the parser), read-only via `SET SESSION TRANSACTION READ ONLY` (connection fails if it cannot be set), `SET SESSION max_execution_time` from statement timeout (MySQL) / `max_statement_time` (MariaDB).
- [ ] Cancel: `KILL QUERY <connection_id>` from a side connection (capability `SERVER_CANCEL`).
- [ ] Paging, streaming export, edit apply through the existing planner (`RETURNING` absent on MySQL → re-select by identity after insert; `LAST_INSERT_ID()` for auto-increment; MariaDB 10.5+ `INSERT … RETURNING` used where available).
- [ ] Transactions: autocommit modes, isolation levels, savepoints; DDL implicit commit surfaced as a warning in Manual/Smart mode ("this statement commits the open transaction").
- [ ] Error mapping: MySQL error codes + SQLSTATE into `DbError`; positions from messages ("near '…' at line N") mapped back to the editor.
- [ ] Connection features: SSH/proxy (Phase 9 transports), TLS modes, `~/.my.cnf` client section as an auth source, socket file connections (Unix) and named pipes (Windows).

### 16.3 Object model and introspection

- [ ] Present MySQL "databases" as schemas under one database node (as DataGrip does); system schemas grouped.
- [ ] Introspection from `information_schema` (+ `SHOW CREATE …` for sources): tables (engine, row format, charset/collation, auto_increment), columns (incl. generated, invisible columns on MySQL 8.0.23+/MariaDB), indexes (fulltext, spatial, functional), FKs, checks (8.0.16+), views, routines, triggers, events, users/roles.
- [ ] Fingerprints: `information_schema.tables.update_time`/`create_time` plus object counts per schema; validated with the Phase 10 fingerprint harness (accept false positives, zero false negatives).

### 16.4 Language

- [ ] Lexer: backticks, `#` comments, `/*! version-conditional */` comments (parsed as code when the version applies), `\` escapes in strings depending on `NO_BACKSLASH_ESCAPES`, `DELIMITER` client command for routine bodies, user variables `@x`, system variables `@@x`.
- [ ] Grammar: `LIMIT a, b`, `ON DUPLICATE KEY UPDATE`, `REPLACE`, `INSERT IGNORE`, multi-table `UPDATE`/`DELETE`, index hints, `STRAIGHT_JOIN`, window functions (8.0+), CTEs, `LATERAL` (8.0.14+), JSON operators (`->`, `->>`), DDL for tables/indexes/views/routines/triggers/events, MariaDB sequences and `RETURNING`, MariaDB system-versioned tables syntax.
- [ ] Semantic: case sensitivity per `lower_case_table_names` (from `ServerInfo`), schema-qualified names, `USE db` in the script pre-pass.
- [ ] Inspections: enable the engine-agnostic set; add MySQL-specific: implicit commit inside transaction, `GROUP BY` with `ONLY_FULL_GROUP_BY` off.
- [ ] Corpus: MySQL and MariaDB test-suite SQL (statement extraction from `.test` files), thresholds ≥ 97% statement boundaries (no `pg_query`-style oracle: boundary agreement measured against the suites' own statement delimiting).

### 16.5 Tooling enablement

- [ ] DDL generator and diff (Phase 14) for tables, indexes, views, routines, triggers, events; `ALTER TABLE` algorithm/lock options exposed in dialogs.
- [ ] Type mapper pairs MySQL/MariaDB ↔ PG/CRDB/SQLite (Phase 13); `LOAD DATA LOCAL INFILE` fast path when the server allows it, batched `INSERT` otherwise.
- [ ] Dump/restore via `mysqldump`/`mysql` (and `mariadb-dump`/`mariadb`) with discovery and version checks.
- [ ] Explain: `EXPLAIN FORMAT=JSON`, MySQL `EXPLAIN ANALYZE` (tree text, 8.0.18+), MariaDB `ANALYZE FORMAT=JSON`; plan parser into the normalized `Plan`.
- [ ] Admin: users/roles (`mysql.user`, `SHOW GRANTS`), grants editor, `processlist`/`performance_schema.threads` activity, `performance_schema.data_lock_waits` (MySQL) / `information_schema.INNODB_LOCK_WAITS` (MariaDB), `performance_schema.events_statements_summary_by_digest` for top statements, global variables browser.

## Acceptance criteria

1. MySQL 8.0, 8.4, latest and MariaDB current LTS releases pass the conformance suite.
2. Language corpus thresholds met for both engines; completion budget met on a 10k-table MySQL fixture.
3. Editing a table with an auto-increment PK shows the generated id after insert on both engines.
4. Cross-source copy PG → MySQL and MySQL → SQLite pass the round-trip `EXCEPT`-style check (implemented with client-side compare where `EXCEPT` is unavailable).
5. Visual explain renders plans from both engines; activity view kills a query with confirmation.

## Testing

- Conformance suite, corpus, and per-engine snapshots (model, DDL, plans) for each version in CI (service containers).
- `sql_mode` matrix tests (default, `ANSI_QUOTES`, `NO_BACKSLASH_ESCAPES`) for lexer and generated SQL quoting.

## Risks

- **`sql_mode` and version-conditional comments** change parsing: the lexer takes `ServerInfo` into account; tests cover the matrix.
- **MariaDB/MySQL divergence** (JSON, sequences, system-versioning): separate dialect impls sharing a base, gated by capabilities.
- **Driver gaps** (cancel, streaming): ADR fallback plans; Tier 2 allows documented gaps only if the conformance suite records them explicitly.

## Subphases

This phase is too large for one change. It is implemented as the subphases below; each has its own checklist, tests and acceptance. The criteria above are met when all of them are done. Three tracks run side by side after the decisions: driver, language, tooling.

| Subphase | Scope | Depends on | Size |
|---|---|---|---|
| [16a](phase-16a-spikes-and-adrs.md) | ADR-082 (driver crate), ADR-083 (dialects, `ServerInfo`, capabilities, object mapping); spike S23; test servers | Phases 11–15 | M |
| [16b](phase-16b-driver.md) | `saveslot-mysql`: profiles, session init, streaming, cancel, errors, capabilities, conformance | 16a | L |
| [16c](phase-16c-connection-features.md) | Proxies, TLS, auth plugins, `~/.my.cnf`, sockets and named pipes | 16b | M |
| [16d](phase-16d-object-model.md) | Object model, introspection, fingerprints, describe | 16b | L |
| [16e](phase-16e-grid-editing-transactions.md) | Paging, apply with auto-increment keys, transactions, implicit-commit warning | 16d | L |
| [16f](phase-16f-lexer-and-grammar.md) | Lexer, grammar, `sql_mode` matrix, corpus | 16a | L |
| [16g](phase-16g-semantics-and-inspections.md) | Resolution, completion, MySQL inspections, completion budget | 16f, 16d | M |
| [16h](phase-16h-ddl-and-diff.md) | DDL generator, diff, online DDL options, DDL to model | 16d, 16f | L |
| [16i](phase-16i-transfer-and-dump.md) | Type mapping, `LOAD DATA`, cross-source copy, dump and restore | 16e | L |
| [16j](phase-16j-explain.md) | Explain requests, plan parsers, safe Explain Analyze | 16b | M |
| [16k](phase-16k-administration.md) | Users and grants, activity, locks, settings, top statements; `docs/user/mysql-mariadb.md` | 16d, 16j | L |

Suggested order:

- **Driver track:** 16a → 16b → 16d → 16e → 16i; 16c any time after 16b.
- **Language track:** 16f after 16a, then 16g once 16d is in.
- **Tooling track:** 16h after 16d and 16f; 16j after 16b; 16k after 16d and 16j.

## Definition of done

Acceptance criteria green; `docs/user/mysql-mariadb.md` with the Tier 2 feature list and known differences.
