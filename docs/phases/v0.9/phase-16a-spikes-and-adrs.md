# Phase 16a: Spikes and decisions

| | |
|---|---|
| **Parent** | [Phase 16](phase-16-mysql-mariadb.md) §16.1 |
| **Depends on** | Phases 11–15 |
| **Unblocks** | 16b (ADR-082, test servers), 16f (ADR-083, S23), every later 16 subphase |
| **Size** | M |
| **Status** | Implemented in the working tree, not committed and not marked complete. Done: ADR-082 (`mysql_async` 0.37.1), ADR-083 (dialects, capabilities, object-model mapping), spikes S22/S23 with fixtures and live checks of every text form, test servers (MySQL 8.0, 8.4, 9; MariaDB 10.11, 11.8; TLS twins) in `dev/docker-compose.yml`. Not verified: the `just` recipes and the CI jobs were never run in CI; the nightly matrix has not exercised `mysql_native_password` on MySQL 8.0. |

## Goal

Pick the MySQL driver, decide how MySQL and MariaDB fit into the dialect and capability scheme, learn exactly what text the servers send back for every type, and stand up the test servers. No product code ships here, apart from test infrastructure.

## Work

- [ ] **ADR-082: MySQL driver crate (roadmap Q1).**
  - Candidates: `mysql_async` and `sqlx` (MySQL module). Each is tried against a real MySQL 8.4 and MariaDB LTS server, not judged from its docs.
  - Criteria: text protocol for arbitrary types (ADR-003); result column metadata with origin table and column (for `TableDescription`, ADR-009); streaming large results row by row without buffering the whole set; a second connection for `KILL QUERY`; TLS through rustls with the same verification rules as PostgreSQL; auth plugins `caching_sha2_password`, `mysql_native_password`, MariaDB `ed25519`; multi-statement text and multiple result sets; `LOAD DATA LOCAL INFILE` with a client-supplied stream; runs on the shared `DriverRuntime` (tokio) without a runtime of its own.
  - Where the driver lives: a new `saveslot-mysql` crate that `saveslot-pg` depends on and dispatches to, as it does for `saveslot-sqlite` (ADR-018), so `SessionHandle` stays the one handle the app and the conformance suite see. The ADR states the new arrow in the crate graph; CLAUDE.md and `scripts/check-deps.sh` change with 16b.
  - Gaps recorded with their fallback (Tier 2 allows a gap only if the conformance suite records it).
- [ ] **ADR-083: MySQL and MariaDB dialects.**
  - `saveslot-sql::Dialect` gains `MySql` and `MariaDb`; differences stay feature flags over one grammar (ADR-022), with MariaDB and MySQL sharing a base and differing by flag (JSON, sequences, `RETURNING`, system versioning).
  - `saveslot-core::Dialect` gets MySQL and MariaDB implementations (today `dialect_for` hands both the PostgreSQL dialect): backtick quoting, `?` parameters with a cast strategy for the text protocol, literals under `NO_BACKSLASH_ESCAPES`, `ANSI_QUOTES` handling, `explain_sql`, read-only session SQL.
  - `ServerInfo` (today engine, capabilities, version, user, database, TLS, read-only) gains what parsing and quoting depend on: version and flavour, `sql_mode`, `lower_case_table_names`, `character_set_server`. The lexer takes it as configuration, never queries it.
  - New `Capabilities` flags (ADR-017) for what differs from the existing set: implicit-commit DDL (the inverse of `TRANSACTIONAL_DDL`), auto-increment, `LOAD DATA LOCAL`, events, MySQL client tools. The UI never branches on `EngineKind`.
  - The object model mapping: a MySQL server is one database node with its "databases" as schemas (as DataGrip does), system schemas grouped.
- [ ] **Spike S23: text formats.** Under the session settings 16b will use (`SET NAMES utf8mb4`, `time_zone`, the server's `sql_mode`), collect the text form of every type on each supported version: `BIT`, `YEAR`, `SET`, `ENUM`, `JSON` (MySQL binary, MariaDB `LONGTEXT` alias), spatial types, `DECIMAL(65,30)`, `TIME` beyond 24 h, zero dates, fractional seconds, `BINARY`/`BLOB`, unsigned integers at their limits, generated and invisible columns. Committed as fixtures; each type gets a decision in `saveslot-core::value` (category, display, edit, parameter cast).
- [ ] **Test servers.**
  - `dev/docker-compose.yml`: MySQL 8.0, 8.4 LTS, latest; MariaDB current LTS releases; a TLS variant of one of each.
  - Env vars `SAVESLOT_TEST_MYSQL_URL`, `SAVESLOT_TEST_MYSQL_TLS_URL`, `SAVESLOT_TEST_MARIADB_URL`, `SAVESLOT_TEST_MARIADB_TLS_URL`; a test whose variable is unset skips itself, as today.
  - `.github/workflows/integration.yml`: the version matrix as service containers; nightly runs every version, pull requests the newest of each.
  - CLAUDE.md lists the new variables; the rule "passes on PostgreSQL and CockroachDB" grows to MySQL and MariaDB wherever a feature has the capability.

## Tests

- The spike's fixtures, read by a test that fails if a server's output changes.
- The test servers start, accept the env var URLs, and a smoke test connects with the chosen driver to each.

## Acceptance

ADR-082 and ADR-083 written and accepted by the owner; S23 fixtures committed for every supported version; the test servers run locally and in CI.

## Docs

ADR-082, ADR-083, `docs/decisions/spikes.md` (S23), CHANGELOG.
