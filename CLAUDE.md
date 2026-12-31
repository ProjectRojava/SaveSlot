# SaveSlot

Native Rust database client for PostgreSQL, CockroachDB and SQLite, built on GPUI + GPUI Kit (`gpui-kit =0.12.0`). Work is planned phase by phase in `docs/phases/vX.Y/phase-N-*.md` (one folder per release; v0.1 is phases 0–8);
design lives in `docs/design.md`; decisions in `docs/decisions/ADR-NNN-*.md` (next free number: ADR-110). User docs in `docs/user/`.

## Commands

```bash
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace            # needs the test servers (env vars below)
./scripts/check-deps.sh           # enforces the dependency rules
./scripts/trim-target.sh          # caps the size of target/
```

Run `./scripts/trim-target.sh` after finishing each task: `target/` otherwise grows to hundreds of GB. Claude Code also runs it from a Stop hook (`.claude/settings.json`). The limit is 40 GB (`SAVESLOT_TARGET_LIMIT_GB` overrides it). Build into the default `target/`, so that one limit covers every build.

Integration and UI tests read `SAVESLOT_TEST_PG_URL`, `SAVESLOT_TEST_PG_TLS_URL`, `SAVESLOT_TEST_CRDB_URL`, `SAVESLOT_TEST_CRDB_TLS_URL`, `SAVESLOT_TEST_POSTGIS_URL` (PostGIS, for the geo viewer), `SAVESLOT_TEST_SEED_URL` (the seeded PostgreSQL image, `dev/seed/README.md`), and for MySQL and MariaDB `SAVESLOT_TEST_MYSQL_URL`, `SAVESLOT_TEST_MYSQL_TLS_URL`, `SAVESLOT_TEST_MARIADB_URL` and `SAVESLOT_TEST_MARIADB_TLS_URL` (`dev/mysql/README.md`). A test whose variable is unset skips itself.
Everything that touches the database must pass on **both** PostgreSQL and CockroachDB, on SQLite where the feature applies, and on MySQL and MariaDB wherever the feature's capability is set for them (the conformance suite runs on every engine whose server is available).

## 1. Coding standards

- Verify before claiming done: fmt, clippy (`-D warnings`) and the full test suite must pass. Run flaky-prone (async/UI) suites more than once.
- Report outcomes honestly: say what was not verified (e.g. UI never seen in a real window, behaviour only exercised by direct action dispatch).
- Keep changes scoped to the request. No drive-by refactors, no speculative features, no dead code kept "for later". Delete unused code instead of `#[allow(dead_code)]`.
- Test-only helpers are `#[cfg(test)]`. Tests use unique table names per test (tests share servers) and clean up after themselves; serialise tests that share a table.
- Prefer pure, unit/property-tested logic in `saveslot-core`; UI tests only prove wiring.
- Comments explain *why* (constraints, server quirks, invariants), not what. Module docs (`//!`) state purpose and boundaries.
- SaveSlot stays at **0.x** (beta). Never plan, name or promise a 1.x version (in docs, plans, ADRs, comments or UI) unless the owner explicitly says so (ADR-046); later work goes to v0.10, v0.11, ….
- Don't mark a phase doc complete, commit or push unless asked. When asked to commit, end the message with the attribution line required by the session.
- Every non-obvious decision (protocol, SQL strategy, safety trade-off) gets an ADR; every user-visible feature gets a page in `docs/user/`.
- **Every change updates `CHANGELOG.md`, no exceptions**: features, fixes, behaviour changes, new dependencies, refactors, tests, docs, ADRs, spikes and phase work alike. Add or extend a line under `## [Unreleased]` in the same change (same commit), in Keep a Changelog form (`Added`, `Changed`, `Fixed`, `Removed`). Put internal work (refactors, tests, dependencies, docs, ADRs) under a `### Internal` heading: it stays in the changelog, and the release notes leave it out. Check the changelog is in the diff before saying a change is done or committing it.
- **Changelog entries are short and written for the end user**:
  - One change per entry, in one or two short sentences: what is different for the user and, if it only applies there, which database or feature. Leave out the cause, the implementation and the history; those belong in the commit message or an ADR.
  - Use everyday words and the names shown in the app. No code names, file paths, function names, error codes or phase numbers outside `### Internal`. `### Internal` entries may use them, but stay just as short.
  - If a GitHub issue is related, end the entry with its link: `([#17](https://github.com/ProjectRojava/SaveSlot/issues/17))`. Look for one with `gh issue list --state all --search "<words>"`. If there is none, add nothing; never guess a number.
  - Example: "MySQL: schemas load again on the newest MySQL 9 releases." Not: "The change detector hashed catalog rows with `MD5()`, which MySQL 9 no longer has, so it now uses `SHA2()`."

## 2. Rust standards

- Edition 2024, MSRV 1.100 (`rust-version` in `Cargo.toml`), stable toolchain with rustfmt + clippy. Format with `cargo fmt --all`; don't hand-format around it.
- No `unwrap`/`expect`/`panic!`/indexing that can fail on user, server or file data. `expect` is acceptable only for true invariants, with a message that states the invariant.
- Errors are typed enums per layer (`thiserror`-style), carry context (SQLSTATE, which change/statement), and are mapped to user-facing text at the UI edge only. Large `Err` variants may use `#[allow(clippy::result_large_err)]` at the function, not the crate.
- Never `unsafe` without a documented safety argument and an ADR.
- Use iterators and `let`-chains where they read clearer; collapse nested `if` per clippy. Avoid complex inline types: name them with `type` aliases.
- Async: futures returned from the driver are executor-agnostic. No blocking calls inside async code or on the GPUI main thread.
- Slice and string handling must respect UTF-8 boundaries; never split `&str` by byte offset without `is_char_boundary` (lexers and cell previews are fuzz/property-tested for this).
- Public API surface is minimal: `pub(crate)`/`pub(super)` by default; re-export deliberately from `lib.rs`/`mod.rs`.
- Dependencies: add sparingly, pin exact versions where the ecosystem is unstable (GPUI Kit is pinned `=0.12.0`).

## 3. Architecture guardrails

Crates and their direction of dependency (arrows = "may depend on"):

`saveslot-app` → `saveslot-pg`, `saveslot-store`, `saveslot-model`, `saveslot-core`, `saveslot-transfer`; `saveslot-transfer` (ADR-049) → `saveslot-pg`, `saveslot-core`, `saveslot-model`; `saveslot-pg` → `saveslot-core`, `saveslot-model`, `saveslot-net`, `saveslot-sqlite`, `saveslot-mysql`, `saveslot-duckdb` (feature `duckdb`, on by default); `saveslot-sqlite` → `saveslot-core`, `saveslot-model`; `saveslot-mysql` (ADR-082: MySQL and MariaDB over `mysql_async`; `saveslot-pg` dispatches to it as it does to SQLite) → `saveslot-core`, `saveslot-model`, `saveslot-net`; `saveslot-duckdb` (ADR-109; `saveslot-pg` dispatches to it as it does to SQLite) → `saveslot-core`, `saveslot-model`; `saveslot-model` → `saveslot-core`; `saveslot-store` → `saveslot-core`, `saveslot-model`; `saveslot-net` has no workspace dependencies. `saveslot-sql` (lexer, parser, rowan CST, statement framing; no workspace dependencies, ADR-022) is used by `saveslot-core`, which re-exports `split`/`tokenize`. `saveslot-lang` (semantic analysis, ADR-025; later completion and formatter) → `saveslot-sql`, `saveslot-model`, `saveslot-core`; `saveslot-app` may depend on both (not yet wired). `saveslot-schema` (ADR-059: schema diff and DDL generation) → `saveslot-model`, `saveslot-core`, `saveslot-lang`; `saveslot-app` depends on it. `saveslot-diagram` (ADR-070: ER diagram layout and export) → `saveslot-model`, `saveslot-core`; `saveslot-app` depends on it. `saveslot-conformance` (tests only) → `saveslot-pg`, `saveslot-model`, `saveslot-core`, `saveslot-schema`, `saveslot-lang` (completion timing).

- **`saveslot-core`**: pure model, SQL generation, planning (`edit`, `describe`, lexer). No I/O, no UI, no async runtime. Anything decidable without a connection lives here and is unit/property tested.
- **`saveslot-pg`**: driver. `DriverRuntime` (tokio) owns all I/O; `SessionHandle` is an actor with commands. Values travel as text protocol (ADR-003). SQLite sessions are the same handle served by a `saveslot-sqlite::Engine` on a dedicated OS thread (ADR-018), and DuckDB sessions likewise by a `saveslot-duckdb::Engine` (ADR-109); MySQL and MariaDB sessions are the same handle served by an async actor over a `saveslot-mysql::Connection`, cancelled with `KILL QUERY` on a side connection (ADR-082).
- **`saveslot-schema`** (ADR-059): pure schema diff and DDL code over the object model; no I/O, no UI.
- **`saveslot-diagram`** (ADR-070): pure ER diagram scene, layout, edge routing and export (SVG, PNG, Mermaid, PlantUML, DBML). No UI, no I/O.
- **`saveslot-model`**: the typed object model (databases, schemas, every object kind, dependency edges), its lookup index, versioned per-schema codec, level choice and refresh decisions (ADR-019). Pure data and logic: drivers fill it, the store keeps it, the UI reads it.
- **`saveslot-mysql`** (ADR-082, ADR-083): MySQL and MariaDB driver over `mysql_async` on the caller's tokio runtime: connect, session init (UTF-8, UTC, read-only guard, statement timeout), run, stream in bounded batches, `KILL QUERY`. Values come back as text. TLS, proxies and socket files, and the refusal to send a password over a plain link. Introspection reads `information_schema` into the `saveslot-model` objects. No GPUI, no runtime of its own, no workspace dependency beyond `saveslot-core`, `saveslot-model` and `saveslot-net`.
- **`saveslot-sqlite`**: synchronous SQLite engine (rusqlite): open modes, introspection, apply, streaming, interrupt. No runtime, no UI.
- **`saveslot-duckdb`** (ADR-109): DuckDB engine over the `duckdb` crate, built from source. Holds one open database per file in the process: every session is a connection of it, and SaveSlot never opens or reads a database file it has open, and refuses statements that name one. Reads the catalog into the `saveslot-model` objects. No runtime, no UI.
- **`saveslot-conformance`**: the engine-generic driver suite; every engine passes the same tests through `SessionHandle`. SQLite and DuckDB always run; PG/CRDB need the env vars.
- **`saveslot-store`**: config, keychain, the local SQLite database (`saveslot.db`: history, console drafts, the cached object model), password-source lookups, export files.
- **`saveslot-transfer`** (ADR-049): data movement. Format readers and writers (over `std::io`), compression, and the pipeline that streams batches between files and sessions with bounded memory, progress and an error policy. No GPUI, no `tokio`: it awaits `SessionHandle` futures and runs file I/O on its own threads. Load SQL and type mapping (`saveslot-core::type_map`) stay in `saveslot-core`.
- **`saveslot-net`**: proxy transports (SOCKS5, HTTP CONNECT). No GPUI, no database knowledge.
- **`saveslot-app`**: the only crate that may depend on GPUI / GPUI Kit. It must not own or spawn a tokio runtime and must not depend on `tokio`/`tokio-postgres` directly (`scripts/check-deps.sh` enforces this).
- UI never builds SQL by string concatenation of user data; it asks `saveslot-core` for plans and `saveslot-pg` to execute them.
- Table descriptions (`TableDescription`/`RowIdentity`, ADR-009) are the contract for what is editable; don't re-derive identity in the UI.
- Bounded reads only: the editor fetches with `SELECT * FROM (<stmt>) AS saveslot_t LIMIT n+1`; no server-side cursors (CockroachDB cursors are eager and uncancellable, ADR-008).
- Cancellation must be reliable: use `cancel_until_idle` for cancel paths (cancel is re-sent until the session is idle).
- Server differences are explicit: the UI branches on `Capabilities`, never on `EngineKind` (ADR-017; `check-deps.sh` enforces it). SQL shape comes from `saveslot_core::Dialect`; catalog queries branch on the engine in the drivers. Keep catalog queries filtered by regclass oid on CockroachDB (name filters are slow).
- GPUI: state in entities, async work via `cx.spawn`/`spawn_in`, actions + key contexts for input (defined in `actions.rs`/`keymap.rs`), no work in `render`. Use child modules (`mod x;` inside the parent file) when a submodule needs private fields.

## 4. Nomenclature guidelines

- Product name is **SaveSlot** (ADR-001); crates `saveslot-*`; binary `saveslot`; env vars `SAVESLOT_*`.
- Rust naming: `snake_case` functions/modules/files, `UpperCamelCase` types/traits/enum variants, `SCREAMING_SNAKE_CASE` consts, no abbreviation beyond established ones (`crdb`, `pg`, `ui`, `sql`, `tx`).
- Domain vocabulary (use consistently in code, UI text and docs; see `CONTEXT.md`): *profile* (saved connection), *workspace* (a folder opened as a SQL project; never the main window), *main window* (the window of a connected data source), *session* (live connection actor), *relation* (table/view/etc.), *row identity* / *row key*, *change set*, *plan*, *apply*, *conflict*, *ambiguous commit*, *pending changes*.
- Actions are verb-first UpperCamelCase (`EditCell`, `ApplyChanges`); key contexts are `CTX_*` constants; test-only accessors end in `_for_test`.
- Tests are named as sentences describing behaviour (`a_concurrent_change_marks_the_row_and_nothing_is_applied`); test tables are prefixed `phaseN_`.
- Files: phase docs `phase-N-<topic>.md`, ADRs `ADR-NNN-<topic>.md`, user docs `docs/user/<topic>.md` (kebab-case).
- UI copy: sentence case, plain language, say what happened and what to do next; errors name the cell/row/statement and the SQLSTATE.

## 5. Safe practices

**Data safety (the product's core promise)**
- Never write to a user's database without an explicit apply step. Edits are buffered; review shows the exact SQL; production-tagged profiles need an explicit confirmation.
- All applied changes run in one transaction; roll back on any error. Optimistic checks (`IS NOT DISTINCT FROM`) on every edited column and the row identity prevent lost updates; a row-count mismatch is a conflict, never silently ignored.
- Parameterise values (`$n::text::<type>`); quote identifiers with `quote_ident`; the literal "Copy SQL" path uses `quote_literal` and the lexer so strings/comments are never mis-substituted.
- Retry only serialization failures (40001), bounded with backoff and jitter. **Never retry an ambiguous commit** (connection lost at COMMIT, 40003): refresh, keep the changes, tell the user.
- Read-only profiles and non-editable relations must refuse at the planner and at the session, before `BEGIN`.
- Guard destructive UI paths (sort, filter, refresh, close tab, disconnect, quit) when pending changes exist.

**Secrets and privacy**
- Passwords live in the OS keychain, never in config files, logs, history, test output or commit messages. History records placeholders, not values.
- Don't log row data or connection strings with credentials. Redact in error messages.
- TLS defaults must stay secure; weakening verification requires an explicit user setting and an ADR.

**Working in the repo**
- Tests may only create/drop objects with `phaseN_`/test prefixes on the dedicated test servers; never run destructive SQL against anything else. Don't point tests at a user's real database.
- Don't commit `.env`, credentials, or local settings. Check `git status` before committing; don't force-push or rewrite pushed history without being asked.
- Before deleting or overwriting files or data, look at the target first.
- Run long or hanging commands in the background with a timeout; cancel stale database sessions that would hang later tests.

## Agent skills

### Issue tracker

GitHub Issues on `ProjectRojava/SaveSlot`, via the `gh` CLI. See `docs/agents/issue-tracker.md`.

### Triage labels

Default vocabulary (`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`). See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: `CONTEXT.md` at the root; ADRs live in `docs/decisions/` (not `docs/adr/`). See `docs/agents/domain.md`.
