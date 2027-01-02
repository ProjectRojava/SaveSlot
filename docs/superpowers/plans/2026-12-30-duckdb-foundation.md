# DuckDB foundation (Phase 19, plan 1 of 5) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A DuckDB file or in-memory database connects, runs, streams and cancels statements, applies edits safely, and fills the explorer, all through `SessionHandle`.

**Architecture:** A new `saveslot-duckdb` crate holds a synchronous `Engine` over one DuckDB connection, shaped like `saveslot-sqlite::Engine`. `saveslot-pg` runs each engine on its own OS thread. The SQLite serve loop becomes generic over a small `EmbeddedEngine` trait, so both embedded engines share it. A process-wide registry gives every session of one file the same DuckDB `Database`.

**Tech Stack:** Rust 1.100 edition 2024, `duckdb` =1.20001.0 (bundles DuckDB 2.0.1, C++17), Arrow 60.2.

**Spec:** [Phase 19](../../phases/v0.11/phase-19-duckdb.md), sections 19.1, 19.2 and 19.3.

## How Phase 19 is split

Phase 19 covers several separate subsystems, as Phase 16 did, so it gets five plans. Each leaves working software. Plans 2–5 are written when plan 1 is done, because they build on its interfaces and on the rest of spike S28.

| Plan | Spec | Delivers | Needs |
|---|---|---|---|
| **1. Foundation** (this one) | 19.1–19.3 | Decisions, driver, sessions, profile and form, explorer model | – |
| 2. Grid and loading | 19.6 grid, import, export | Nested values in the value editor, typed categories (`HUGEINT` and others; `TypeCategory::of_column` only knows `VARCHAR` so far, so a data search with numbers, UUIDs or JSON ticked skips them), enum labels, client aggregates, loads through the appender, Parquet export from Arrow batches | 1 |
| 3. Files in place | 19.4 | **Open data file…**, drag and drop, sniffer preview, recent files | 1 |
| 4. Language | 19.5 | Dialect in `saveslot-sql` and `saveslot-lang`, completion, sqllogictest corpus (≥ 97% statement boundaries) | 1 |
| 5. Schema tools and release docs | 19.6 rest, definition of done | Type map, DDL and diff, view and sequence dependencies, `EXPORT`/`IMPORT DATABASE`, explain, `docs/user/duckdb.md`, roadmap §4 | 1, 2, 4 |

Plans 2, 3 and 4 do not depend on each other. **v0.11.0 must not ship before plan 5 is done**: the roadmap says a new engine never ships half-working.

## What the probe already showed

Measured on 2026-12-30 with `duckdb` 1.20001.0 on macOS arm64. All results: [spikes/duckdb](../../../spikes/duckdb/RESULTS.md). Linux and Windows are not measured yet.

| Finding | Consequence |
|---|---|
| Clean release build: 2 min 34 s on this Mac, 22 minutes of processor time. A stripped program with little but DuckDB (Parquet, JSON, ICU) is 49.9 MB. | Owner decision 1. CI time is unmeasured. |
| The crate's default features download a prebuilt library at build time. | `default-features = false`, always `bundled`. |
| **Opening and closing the file a second time in the same process drops DuckDB's lock.** Even `std::fs::read` does it. Another program could then open the file for writing, although ours still had it open. | One `Database` per file per process, and SaveSlot never opens the file itself while it is connected. |
| `autoinstall`/`autoload` off is **not enough**: `INSTALL httpfs` still downloaded and `LOAD` ran it, and a user's `SET` turns auto-install back on. | The four-part lock-down in Task 4. |
| `Connection::is_autocommit()` always returns `true`. | Ask DuckDB: `txid_current()` stays the same inside a transaction and changes outside one. |
| Any error, also a misspelt table name, aborts the open transaction. **`COMMIT` then reports success and saves nothing.** | Report it as `ROLLBACK`, as PostgreSQL does. |
| `UPDATE … RETURNING` on a table that a foreign key points to fails with a false foreign key error. Without `RETURNING` it works. | Count matched rows from the driver, as for MySQL. |
| Updating a `LIST` column of such a table fails the same way, with or without `RETURNING`. | Cannot be avoided: reported as what it is, documented in plan 5. |
| `rowid` changes when a list value is updated and when the file is reopened. | Not an identity: owner decision 2. |
| `prepare()` with several statements runs all but the last. | The engine refuses more than one statement. |
| `value → text → value` was lossless for 30 scalar types, `BLOB` as hex, and generated `LIST`, `ARRAY`, `STRUCT` and `MAP` values. | Values travel as text (ADR-003). |
| **`UNION` and `VARIANT` are not lossless**: a number in a union comes back as text. | Columns whose type contains one are read-only (Tasks 2 and 6). |
| A write conflict rolls back cleanly and the same edit then succeeds. A duplicate key from another session shows up only at `COMMIT`. | Conflicts are retried; the duplicate is `23505`, not a retry. |
| No `SAVEPOINT`, no statement timeout setting. Interrupt from another thread works (305 ms for a 300 ms delay), and a late one does no harm. | No `SAVEPOINTS` capability; timeouts use the interrupt. |
| NULLs sort last for `ASC` **and** `DESC`. | Paging states the NULL order. |

## Owner decisions

The plan assumes the first answer. Task 1 ends by asking the owner to accept the ADR; tasks 2–8 wait for that.

1. **About 50 MB more in the app** (the release binary is 113 MB today): accept it, behind a default-on `duckdb` feature as for Parquet.
2. **Tables without a primary key or a `NOT NULL` unique constraint are read-only**, with the reason shown. DuckDB tables often have no key, so this will be noticed. The alternative is `rowid` plus a comparison of every column. It needs planner work and a proof that ids are never reused, so it would be its own change.

## Global Constraints

- Edition 2024, MSRV 1.100; `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `./scripts/check-deps.sh` and `cargo test --workspace` pass.
- `duckdb = "=1.20001.0"`, `default-features = false`, features `bundled`, `json`, `parquet`, `bundled-icu`. Its Arrow resolves to the pinned 60.2.0; no second Arrow in `Cargo.lock`.
- `saveslot-duckdb` depends only on `saveslot-core`, `saveslot-model` and `duckdb`. No GPUI, no tokio, no `unsafe` (the workspace forbids it).
- The UI branches on `Capabilities`, never on `EngineKind` (ADR-017).
- No `unwrap`/`expect`/failing indexing on user, file or server data.
- DuckDB never downloads code. No test may reach the network.
- Only `phase19_` objects, in temporary folders, in tests.
- Work on the branch the checkout is on (`v0.11`), no worktrees. **Commit only when the owner has asked for commits**; otherwise skip the commit steps and leave the changes in the tree.
- Every task adds its `CHANGELOG.md` line: user-visible under `Added`, the rest under `### Internal`.
- Run `./scripts/trim-target.sh` after each task.

## Review Focus

1. The same file opened through a symlink or a relative path: it is one `Database`, and another program still cannot write to it (Task 3).
2. A console statement ending in `-- comment` or `;`: it runs like any other (Task 5).
3. `COMMIT` after a mistake inside a transaction: SaveSlot says it was rolled back and never claims the work was saved (Task 5).
4. A read-only profile on a file that another profile has open for writing: writes are refused (Task 4).
5. Disconnecting an in-memory database while a second tab still uses it: the data stays until the last session closes, then it is gone (Task 3).

## File Structure

| File | Responsibility |
|---|---|
| `spikes/duckdb/` | Probe programs and `RESULTS.md` (not in the workspace) |
| `docs/decisions/ADR-109-duckdb-engine.md` | The DuckDB counterpart of ADR-018 |
| `crates/saveslot-core/src/duckdb.rs` | `DuckDbDialect`, error mapping from text (pure) |
| `crates/saveslot-duckdb/src/registry.rs` | One `Database` per file per process |
| `crates/saveslot-duckdb/src/config.rs` | Open configuration, extension lock-down |
| `crates/saveslot-duckdb/src/lib.rs` | `Engine`: open, info, execute, query, stream |
| `crates/saveslot-duckdb/src/text.rs` | Which statements are read as text, and how |
| `crates/saveslot-duckdb/src/{tx,deadline,apply,schema_run}.rs` | Transaction state; statement timeout; edits; schema changes |
| `crates/saveslot-duckdb/src/{introspect,model}.rs` | Catalog reads; fingerprint and `SchemaModel` |
| `crates/saveslot-pg/src/session/embedded.rs` | `EmbeddedEngine` trait and the shared serve loop (from `session/sqlite.rs`) |
| `crates/saveslot-pg/src/session/duckdb.rs` | Connecting a DuckDB session |

---

### Task 1: Spike results and ADR-109

**Files:**
- Create: `spikes/duckdb/{Cargo.toml,RESULTS.md,src/bin/*.rs}`, `docs/decisions/ADR-109-duckdb-engine.md`
- Modify: `docs/decisions/spikes.md` (S27 and S28), `CHANGELOG.md`

**Interfaces:** Produces the accepted ADR. Later tasks follow it where it differs from this plan.

- [x] **Step 1: Write the probes** in `spikes/duckdb`, one program per question, each printing what it saw: `types`, `locks`, `transactions`, `extensions`, `rowid`, `stream`. They must reproduce every row of the table above. Run `extensions` with the network blocked (macOS: `sandbox-exec -p '(version 1)(allow default)(deny network*)'`; Linux: `unshare -rn`) and with `HOME` set to a temporary folder.
- [x] **Step 2: Fill the gaps of S28.** Generated nested values for `types` (quotes, backslashes, braces, commas, line breaks, `NULL` against `'NULL'`, empty strings; 10,000 values per nested type); whether a write conflict leaves the session clean after `ROLLBACK`; whether swapping the values of two rows in a unique column fails inside one transaction; the message for a file from a newer DuckDB.
- [ ] **Step 3: Fill the gaps of S27.** Clean and incremental build time and stripped size on Linux and Windows (MSVC). This needs a CI run, so **ask the owner before pushing a branch for it**; without it, mark those cells "not measured". Note that on Linux the program now needs `libstdc++6` and `libgcc-s1`. **Open:** only macOS is measured.
- [ ] **Step 4: Check the dependencies.** `cargo deny check` in a copy of the workspace with the dependency added. Expected: licences pass (the crate is MIT); add to `deny.toml` only with a reason. **Open:** `cargo deny` is not installed here; the licences were checked by hand for the macOS tree.
- [x] **Step 5: Write ADR-109**, under two pages: threading and the registry, the lock rule, open modes, extension policy, text values, transaction state, errors, identity, retries, the default-on feature, and what was rejected (prebuilt `libduckdb`; `rowid` identity; formatting values in Rust).
- [ ] **Step 6: Stop.** Ask the owner to accept the ADR and the two owner decisions.

---

### Task 2: Engine kind, capabilities, dialect and profile

**Files:**
- Create: `crates/saveslot-core/src/duckdb.rs`
- Modify: `crates/saveslot-core/src/{engine,dialect,profile,page,keyset,script,load,workspace,lib}.rs`, `crates/saveslot-core/src/archive/{check,connections}.rs`, `crates/saveslot-store/src/{connections,newer,foreign}.rs`, and every exhaustive `match` on `EngineKind`
- Test: in the same modules

**Interfaces:**
- Produces:
  - `EngineKind::DuckDb` (saved as `duckdb`, shown as `DuckDB`)
  - `Capabilities(u128)`: bit 62 of the `u64` is taken, and this task needs two more
  - `Capabilities::FILE_BACKUP` (the SQLite backup and restore dialogs) and `Capabilities::ROW_ERRORS_KEEP_TRANSACTION` (a refused row leaves the transaction usable). Both are set for SQLite only. `LOCAL_FILE` stands for all three today, which is wrong for DuckDB.
  - `DuckDbSettings { path: PathBuf, open_mode: DuckDbOpenMode }`, `DuckDbOpenMode { ReadWrite, ReadOnly, Create, Memory }` (default `ReadWrite`, kebab-case)
  - `ConnectionProfile::duckdb: Option<DuckDbSettings>`, `ConnectionProfile::duckdb(name, settings) -> Self`
  - `ConnectionProfile::file_path(&self) -> Option<&Path>` and `set_file_path(&mut self, PathBuf)`, for SQLite and DuckDB; `None` in memory
  - `DuckDbDialect`; `Dialect::order_nulls(&self, dir: Dir) -> &'static str`, default `""`
  - `Dialect::read_only_type(&self, type_name: &str) -> Option<&'static str>`, default `None`: why a column of this type cannot be written. `edit.rs::writable` asks it after the generated-column check.

- [x] **Step 1: Write the failing tests**

```rust
#[test]
fn duckdb_offers_what_an_embedded_engine_without_savepoints_can() {
    use Capabilities as C;
    let c = EngineKind::DuckDb.capabilities();
    assert_eq!(c, C::LOCAL_FILE | C::TRANSACTIONS | C::MULTIPLE_DATABASES | C::SCHEMAS
        | C::SERVER_CANCEL | C::STATEMENT_TIMEOUT | C::COMMENTS | C::RETURNING
        | C::UPDATE_DEFAULT | C::TRANSACTIONAL_DDL | C::RUNS_STATEMENTS);
}

#[test]
fn duckdb_values_travel_as_text() {
    let d = dialect_for(EngineKind::DuckDb);
    assert_eq!(d.typed_param(2, "INTEGER[]"), "$2::VARCHAR::INTEGER[]");
    assert_eq!(d.typed_param(1, "BLOB"), "CASE WHEN starts_with($1::VARCHAR, '\\x') THEN unhex(substr($1::VARCHAR, 3)) ELSE encode($1::VARCHAR) END");
    assert_eq!(d.select_expr("\"b\"", "BLOB"), "'\\x' || lower(hex(\"b\"))");
    assert_eq!(d.exact_text_expr("\"b\"", "BLOB"), "'\\x' || lower(hex(\"b\"))");
    assert_eq!(d.select_expr("\"n\"", "HUGEINT"), "\"n\"::VARCHAR");
    assert_eq!(d.literal("a\\b'c"), "'a\\b''c'");
    assert_eq!(d.default_schema(), "main");
    assert!(!d.counts_rows_by_returning() && d.insert_returning());
    assert_eq!((d.order_nulls(Dir::Asc), d.order_nulls(Dir::Desc)), (" NULLS LAST", " NULLS FIRST"));
}

#[test]
fn a_duckdb_union_or_variant_column_is_read_only_at_any_depth() {
    let d = dialect_for(EngineKind::DuckDb);
    for t in ["UNION(n INTEGER, s VARCHAR)", "UNION(n INTEGER)[]", "STRUCT(a VARIANT)"] {
        assert_eq!(d.read_only_type(t), Some("DuckDB's text for it does not keep each value's type"));
    }
    // A field that is only named so is quoted in the type.
    assert_eq!(d.read_only_type("STRUCT(\"UNION\" INTEGER)"), None);
}

#[test]
fn only_a_file_with_a_duckdb_profile_needs_the_newer_release() {
    // sqlite only: `version = 2`, `needs = "0.10.0"`, byte for byte as before
    // with a DuckDB profile: `version = 3`, `needs = "0.11.0"`, and it reads back equal
}
```

Also: a DuckDB profile round-trips through TOML; `Memory` validates without a path; `ReadWrite` on a missing file gives `database file not found: <path>`; `same_target` is false for two in-memory profiles; a page sorted by a nullable column, forwards and backwards, carries the NULL order; a workspace with a DuckDB source keeps its path relative, as for SQLite.

- [x] **Step 2: Run** `cargo test -p saveslot-core -p saveslot-store duckdb`. Expected: does not compile.
- [x] **Step 3: Implement.** The rest of the dialect: `text_expr` is `<expr>::VARCHAR`; `text_param` is `$n::VARCHAR`; `read_only_session_sql` is `None`; `explain_sql` is `EXPLAIN (FORMAT json) …` and `EXPLAIN (ANALYZE, FORMAT json) …`; `nulls_first_when_ascending` is `false`; the type catalogue lists DuckDB's names in lower case. `connections.toml` picks its version and `needs` by whether a DuckDB profile is present, and this release reads up to version 3.
- [x] **Step 4: Go through every engine branch.** `grep -rnE "EngineKind::|is_mysql\(|_ =>" crates --include='*.rs'`: the compiler finds the exhaustive ones, but `_ =>` and `else` silently mean PostgreSQL. Until plans 4 and 5: `script.rs` and `archive/check.rs` read DuckDB with `Dialect::Postgres`; `type_map` reads it as PostgreSQL and reports `Approximate`; `maintenance::offered` returns nothing; the DDL generator and `explain_request` refuse with "not available for DuckDB yet". Replace each read of `.sqlite` that means "the file" with `file_path()` (`workspace.rs`, `workspace_state.rs`, `copy_dialog.rs`, `external_tool.rs`, `connection_manager.rs` and its `details.rs`, `store/foreign.rs`).
  Also `grep -rn LOCAL_FILE crates`: `sidebar.rs` (dump menu) asks for `FILE_BACKUP`; `load_path` (prepared insert) asks for `ROW_ERRORS_KEEP_TRANSACTION`; the form, the connection list and `generate_tab.rs` (one transaction for a steady read) keep `LOCAL_FILE`; `saveslot-schema/src/draft.rs` lets a column have no type by it, which only SQLite allows, and asks for `TABLE_REBUILD` instead.
- [x] **Step 5: Run** `cargo test -p saveslot-core -p saveslot-store -p saveslot-schema -p saveslot-lang` and clippy. Expected: pass; the v0.10 fixtures load unchanged.
- [ ] **Step 6: Commit** `feat(core): DuckDB engine kind, dialect and profile`

**Decided while building it:**
- A blob typed without `\x` is stored as its text, as on MySQL: `unhex(substr(…, 3))` alone would cut off two characters and read the rest as hex.
- `SET search_path = '"schema"'`: DuckDB stumbles over a doubled quote in `SET search_path TO "…"`, and `USE` prefers a database of that name.
- `connect_untracked` refuses a DuckDB profile until Task 7. Before that it would have reached the PostgreSQL connect.
- A settings export needs no newer version: 0.10 leaves a DuckDB connection out by name.
- Left for Task 8: the form keeps a profile's open mode but cannot change it, and `every_engine_has_its_own_icon_in_both_styles` leaves DuckDB out until its icon is drawn. `ddl_dialects()` leaves DuckDB out until plan 4.

---

### Task 3: The crate and the database registry

**Files:**
- Create: `crates/saveslot-duckdb/{Cargo.toml,src/lib.rs,src/registry.rs,src/config.rs}`, `crates/saveslot-duckdb/tests/locks.rs`, `crates/saveslot-duckdb/src/bin/hold_file.rs` (test helper: opens a path, prints `ok` or the error)
- Modify: root `Cargo.toml`, `scripts/check-deps.sh` (both lists), `CLAUDE.md` (crate graph and the crate's entry), `crates/saveslot-app/Cargo.toml` (`.deb` dependencies)

**Interfaces:**
- Consumes: `DuckDbSettings`, `ConnectionProfile::file_path`
- Produces:
  - `registry::open(profile: &ConnectionProfile) -> Result<Lease, CoreError>`
  - `Lease::connect(&self) -> Result<duckdb::Connection, CoreError>` and `Lease::is_read_only(&self) -> bool`; the last `Lease` of a database closes it

- [x] **Step 1: Add the dependency** as in Global Constraints, plus this, because a dev build otherwise compiles DuckDB with its slow internal checks:

```toml
# libduckdb-sys turns on DuckDB's own debug checks when the profile has debug info.
[profile.dev.package.libduckdb-sys]
debug = false
```

Add `libstdc++6, libgcc-s1` to the `.deb` `depends`.

- [x] **Step 2: Write the failing tests** (`hold_file` runs as a second process):

```rust
#[test] fn two_sessions_of_one_file_share_a_database_and_see_each_others_commits()
#[test] fn a_symlink_and_a_relative_path_reach_the_same_database()
#[test] fn another_program_cannot_open_the_file_for_writing_while_any_session_is_open()
#[test] fn the_lock_survives_opening_and_closing_a_second_session()
#[test] fn a_file_held_by_another_program_is_refused_with_a_message_that_names_it()
#[test] fn an_in_memory_database_lives_until_its_last_session_closes()
#[test] fn closing_and_opening_from_many_threads_never_makes_two_databases()
#[test] fn a_file_that_is_not_duckdb_is_refused_at_open()
```

The refusal reads: `<file> is open in another program (<program>, process <pid>). Close it there, or open the file read-only.` The program and process come from DuckDB's message; without them, leave the brackets out. The "read-only" advice only helps when the other program also reads only. DuckDB's message then says "you would be able to open this database in read-only mode"; without that sentence, leave the advice out.

- [x] **Step 3: Implement `registry.rs`.** A process-wide `Mutex<HashMap<Key, Entry>>`, `Entry { root: Connection, leases: usize, read_only: bool }`, `Key::File(PathBuf)` (canonical path; for a file to be created, the canonical parent plus the name) or `Key::Memory(Uuid)` (the profile's id). On Unix also compare device and inode, read with `std::fs::metadata`, which does not open the file. `Lease::drop` closes the root connection **while holding the lock**, or a session opening at that moment would make a second `Database`. Sessions come from `root.try_clone()`. A profile that wants to write to a file already open read-only is refused: `<file> is open read-only in SaveSlot. Disconnect it first, then connect for writing.`
- [x] **Step 4: Run** `cargo test -p saveslot-duckdb`, `./scripts/check-deps.sh`, and `cargo tree -d | grep arrow`. Expected: pass; no duplicate Arrow.
- [ ] **Step 5: Commit** `feat(duckdb): crate with one shared database per file`

**Decided while building it:**
- `registry::open` returns a `Lease` that holds its own connection (`lease.connection()`); there is no `Lease::connect`. A connection that outlived its lease would let a second `Database` be opened on the file.
- `saveslot-model` is not a dependency yet: nothing reads the catalog before Task 7. The `duckdb` feature arrives there too, with the first crate that uses this one.
- The wording of a lock refusal is `saveslot_core::duckdb::lock_refusal`, so that Windows' form is tested on any system.
- A missing file is created only in the `Create` mode; DuckDB would create it in any read-write mode.
- A new session is refused when the file was replaced or removed on disk while another still has it open: both databases would share one `.wal` path.
- An in-memory database is never opened read-only (DuckDB cannot). Task 4 has to hold a read-only profile to reading there.

---

### Task 4: Opening, extension lock-down and read-only

**Files:**
- Modify: `crates/saveslot-duckdb/src/{config,lib}.rs`
- Create: `crates/saveslot-duckdb/tests/{open,extensions}.rs`

**Interfaces:**
- Produces: `Engine::open(profile: &ConnectionProfile) -> Result<Engine, CoreError>`; `Engine::info(&self) -> &ServerInfo`; `Engine::interrupt_handle(&self) -> Arc<InterruptHandle>`; `Engine::ping(&self) -> Result<Duration, CoreError>`; `config::refused(sql: &str) -> Option<DbError>`

- [x] **Step 1: Write the failing tests**

```rust
#[test] fn duckdb_never_installs_or_loads_an_extension() {
    // Each is refused with 0A000 and a message naming SaveSlot's policy:
    // INSTALL httpfs / FORCE INSTALL httpfs / INSTALL httpfs FROM 'http://localhost:1' / LOAD httpfs
    // UPDATE EXTENSIONS / CREATE EXTENSION REPOSITORY …  (also in lower case, after a comment)
    // `SET autoinstall_known_extensions = true` fails, and the setting still reads false.
    // `SELECT * FROM read_xlsx('a.xlsx')` fails and the message names `excel`.
    // The extension folder under the test's HOME does not exist afterwards.
}
#[test] fn local_files_can_still_be_read_and_written()        // read_csv, read_parquet, COPY … TO
#[test] fn ordinary_settings_can_still_be_changed()            // SET threads, SET TimeZone
#[test] fn a_read_only_session_refuses_writes_with_25006()
#[test] fn a_read_only_session_refuses_writes_while_another_session_can_write()
#[test] fn a_read_only_session_cannot_begin_a_writing_transaction()
```

The first test runs in a child process with its own `HOME`. In CI on Linux it also runs under `unshare -rn`, which covers acceptance criterion 6 for this plan.

- [x] **Step 2: Run** `cargo test -p saveslot-duckdb --test extensions`. Expected: FAIL.
- [x] **Step 3: Implement the lock-down** when the registry creates the `Database`, in this order:
  1. Configuration: `autoinstall_known_extensions` and `autoload_known_extensions` off, `allow_community_extensions=false`, `allow_extension_repositories=forbidden`.
  2. `SET allowed_directories` to the root of every drive (`/` on Unix; on Windows this is untried, so the test must read a file on a drive there), then `SET enable_external_access=false`. DuckDB then reads local files, refuses URLs and `LOAD`, and cannot be told otherwise while it runs.
  3. `custom_extension_repository` and `autoinstall_extension_repository` set to a folder that does not exist, so `INSTALL` has nothing to fetch.
  4. `SET allowed_configs` to every name from `duckdb_settings()` except those containing `extension`, `external_access`, `allowed_` or `lock_configuration`. Build the list in Rust: the statement takes no subquery. Then `SET lock_configuration=true`.

  `refused` looks at the first words of the statement's tokens. It gives the clear message and covers DuckDB statements the settings only answer with a network or file error. The spike showed that the settings alone already refuse `INSTALL … FROM '<url>'`. `UPDATE EXTENSIONS` does nothing with none installed.
- [x] **Step 4: Implement sessions.** Each runs `SET errors_as_json=true` and `SET TimeZone='UTC'`, then `USE` with the quoted `profile.database` when it names an attached database, then the startup script. `ServerInfo.server_version` is DuckDB's version (`2.0.1`).
- [x] **Step 5: Implement read-only.** A file no other session has open is opened with `AccessMode::ReadOnly`. If it is already open for writing, the session runs each statement inside `BEGIN TRANSACTION READ ONLY` … `COMMIT`, turns a plain `BEGIN` into the read-only form, and refuses `BEGIN … READ WRITE`.
- [x] **Step 6: Run** `cargo test -p saveslot-duckdb`. Expected: PASS.
- [x] **Step 7: Commit** `feat(duckdb): open modes and no extension downloads`

Decided while building it:
- Every read-only session wraps each statement, also on a file opened read-only: `ATTACH … (READ_ONLY false)` would otherwise give it a writable database. `IMPORT DATABASE` is refused, because its script can end the transaction.
- One statement at a time, refused with `42601`, came from Task 5: without it `COMMIT; DELETE …` leaves the transaction. The division is DuckDB's tokenizer, ported to `core::duckdb::statements`, unicode spaces included.
- From Task 5, only what Task 4 needs: `tx::status`, and `core::duckdb::db_error` with `25006`, `25P02`, `42501`, `42601` and `57014`. Task 5 adds the rest of the table and the position.
- `Engine::run(sql)` runs one statement and drops what it returns. It is the startup script's step, and what `execute` builds on.
- A raw `INSTALL` that DuckDB refuses still leaves an empty `~/.duckdb/extensions` folder. SaveSlot refuses it by name before that.
- The owner chose to refuse statements that name an open database file (`guard.rs`, ADR-109 §3), knowing it is not airtight. **Task 5 has to put every path that runs a user's SQL through it, and check bound values too.**
- Not done: the `unshare -rn` run in CI. It cannot be tried without a push, and Ubuntu runners may not allow it.


---

### Task 5: Running statements

**Files:**
- Create: `crates/saveslot-duckdb/src/{text,tx,deadline}.rs`, `crates/saveslot-duckdb/tests/{execute,values}.rs`
- Modify: `crates/saveslot-duckdb/src/lib.rs`, `crates/saveslot-core/src/duckdb.rs`

**Interfaces:**
- Produces, with the signatures of `saveslot_sqlite::Engine`: `query`, `query_timeout`, `query_params`, `execute`, `execute_bound`, `stream`, `tx_status`
- Produces in core: `duckdb::db_error(message: &str, sql: &str, prefix_bytes: usize) -> DbError`

- [x] **Step 1: Write the failing error tests** in core, from messages the probe captured:

| Type and subtype in the JSON | SQLSTATE |
|---|---|
| Constraint: duplicate key / foreign key / `NOT NULL` / `CHECK` | `23505` / `23503` / `23502` / `23514` |
| Catalog `MISSING_ENTRY`, type Table / other; `ENTRY_ALREADY_EXISTS` | `42P01` / `42704`; `42P07` |
| Binder `COLUMN_NOT_FOUND`; Parser | `42703`; `42601` |
| Interrupt | `57014` |
| TransactionContext "Failed to commit: PRIMARY KEY or UNIQUE constraint violation …" (it has no subtype, so look at this text first) | `23505` |
| TransactionContext: conflict / aborted / read-only | `40001` / `25P02` / `25006` |
| "attached in read-only mode" | `25006` |
| Conversion; IO; Permission; other | `22P02`; `58030`; `42501`; `XX000` |

`position` is a 0-based byte offset: `select 'é', nope from (select 1 a)` reports `13` and must give character `13` (1-based), not 14. An offset inside the prefix SaveSlot added gives `None`. Text that is not JSON still gives a readable message. The detail names DuckDB's own error type.

- [x] **Step 2: Implement `db_error`; run** `cargo test -p saveslot-core duckdb`. Expected: PASS.
- [x] **Step 3: Write the failing statement tests**

```rust
#[test] fn every_type_reads_as_text_and_casts_back_to_the_same_value()   // every type of S28, nested included
#[test] fn blobs_read_as_backslash_x_hex()
#[test] fn duplicate_column_names_are_kept()                 // SELECT 1 AS a, [2] AS a
#[test] fn a_trailing_comment_or_semicolon_does_not_break_a_query()
#[test] fn the_order_of_a_sorted_query_is_kept()              // 1,000,000 rows
#[test] fn insert_returning_shows_nested_values_and_runs_once()
#[test] fn explain_describe_show_summarize_and_pivot_return_rows()
#[test] fn two_statements_in_one_call_are_refused_and_neither_runs()
#[test] fn an_error_inside_a_transaction_marks_it_failed()
#[test] fn committing_a_failed_transaction_reports_rollback()  // tag "ROLLBACK", status Idle, no rows saved
#[test] fn a_timeout_stops_the_statement_and_the_session_goes_on()
#[test] fn streaming_fifty_million_rows_uses_constant_memory()  // stops after 1M rows; RSS grows < 100 MB
```

- [x] **Step 4: Implement `text.rs`.** SaveSlot asks DuckDB for the text instead of imitating it:

```rust
pub(crate) enum Read { Cast(String), Returning(String), Plain }
/// How to run `sql` so that every column arrives as text.
pub(crate) fn plan_read(sql: &str, columns: &[ColumnMeta]) -> Read
```

  - `Cast`, for `SELECT`, `FROM`, `WITH` without a data change, `VALUES`, `TABLE`, `DESCRIBE`, `SUMMARIZE`, `SHOW`, `PIVOT`, `UNPIVOT`: `SELECT #1::VARCHAR, #2::VARCHAR, … FROM (⏎<sql without its last semicolon>⏎)`. The positions keep duplicate names apart, the line breaks end a trailing comment. `BLOB` columns use the hex form of Task 2. Names and types come from `DESCRIBE <sql>` with the same values bound; it does not run the statement.
  - `Returning`, for `INSERT`/`UPDATE`/`DELETE … RETURNING`: `WITH saveslot_r AS (⏎<sql>⏎) SELECT COLUMNS(*)::VARCHAR FROM saveslot_r`.
  - `Plain`, for everything else (`EXPLAIN`, `CALL`, `PRAGMA`, `EXECUTE`): simple values are written in Rust. If `column_logical_type` shows a nested column, refuse **before running** with `0A000`: "Cast the column to VARCHAR to see it here."
- [x] **Step 5: Implement the rest.** `tx.rs`: after each statement ask `txid_current()` twice; equal is `InTransaction`, different is `Idle`, the aborted error is `Failed`. When the status is `Failed` and the statement is `COMMIT` or `END`, run `ROLLBACK` and return that tag. `deadline.rs`: one waiting thread per engine that interrupts at the deadline; the messages match SQLite's (`statement timeout: cancelled after Ns`, `CoreError::Timeout`). `stream` uses `stream_arrow`. Rows changed come from `Statement::execute`; `column_count()` is 1 for statements without rows, so decide by the statement's text, not by that count.
- [x] **Step 6: Run** `cargo test -p saveslot-duckdb` three times (threads and timing). Expected: PASS each time.
- [x] **Step 7: Commit** `feat(duckdb): run, stream and time out statements`

Decided while building it:
- `Engine::dispatch` is the one way to run a user's statement: one statement, no extensions, the open-file check (statement text and bound values), the read-only transaction. `run` is gone; the startup script uses `dispatch`.
- What a statement returns is decided in core (`Statement::shape`: query, change, rows, command) instead of `plan_read`.
- Errors from preparing a statement put `Binder Error: ` before the JSON, which `db_error` now passes over.
- A change with `RETURNING` is read whole, so that a row limit never stops the change. Its column types come from `typeof`, so a result with no rows has names only, and a repeated name is shown with a suffix (`i_1`).
- Arrow writes floats, dates and times differently from DuckDB. `written.rs` writes dates and times itself and hands floats back to DuckDB to format. A timestamp with time zone there is in UTC.
- A passed deadline interrupts again every 20 ms: an interrupt between two of SaveSlot's queries is lost. It is cleared before a read-only transaction is ended.
- The open-file check refuses when the session cannot say what is open, rather than taking it to be nothing.

---

### Task 6: Edits and schema changes

**Files:**
- Create: `crates/saveslot-duckdb/src/{apply,schema_run}.rs`, `crates/saveslot-duckdb/tests/apply.rs`

**Interfaces:**
- Produces: `Engine::apply(&mut self, plan: &EditPlan, opts: ApplyOptions) -> Result<ApplyOutcome, ApplyError>`; `Engine::run_schema(&mut self, statements: &[SchemaStatement], atomic: bool) -> Result<SchemaOutcome, SchemaError>`

- [x] **Step 1: Write the failing tests**

```rust
#[test] fn an_edit_of_every_type_is_applied_without_loss()
#[test] fn a_union_column_is_refused_before_begin_and_the_other_columns_can_be_edited()
#[test] fn a_key_another_session_just_added_is_a_duplicate_key_and_is_not_retried()   // fails at COMMIT, 23505
#[test] fn a_row_changed_by_another_session_is_a_conflict_and_nothing_is_applied()
#[test] fn a_write_conflict_is_retried_and_then_reported_as_a_changed_row()
#[test] fn a_table_another_table_refers_to_can_be_edited()       // false error with RETURNING
#[test] fn a_list_in_such_a_table_reports_the_foreign_key_error_and_rolls_back()   // 23503, not Conflict
#[test] fn an_error_in_the_second_statement_undoes_the_first()
#[test] fn an_open_transaction_or_a_read_only_profile_is_refused_before_begin()
#[test] fn a_failed_commit_rolls_back_and_is_never_ambiguous()
```

- [x] **Step 2: Run** `cargo test -p saveslot-duckdb --test apply`. Expected: FAIL.
- [x] **Step 3: Implement `apply`** on the pattern of `saveslot-sqlite/src/apply.rs` with plain `BEGIN`. For updates and deletes compare the driver's changed-row count with `expect_rows`; an insert runs as planned, because the planner already asks for its columns through `select_expr`. On `40001`, roll back and run the whole plan again up to `opts.max_attempts` with the backoff of `saveslot-mysql/src/apply.rs`, which the spike showed to be clean. Honour `opts.chaos` as MySQL does (SQLite ignores it). `run_schema` follows the SQLite one, without table rebuilds.
- [x] **Step 4: Run** the test again. Expected: PASS.
- [x] **Step 5: Commit** `feat(duckdb): apply edits and schema changes in one transaction`

Decided while building it:
- DuckDB misses delete-against-update and update-against-delete conflicts, so `gate.rs` keeps every commit out while an apply runs (ADR-109 §15). **`apply` and `run_schema` can wait up to 10 seconds, so Task 7 runs them on the session's thread like any statement; a cancel sent while they wait only takes effect once they start.**
- With the gate, another SaveSlot session cannot make an apply's `COMMIT` fail. A key another session committed is refused at the `INSERT`; the commit path is tested inside the crate, without the gate.
- `Chaos::KillBeforeCommit` does nothing, as for SQLite: there is no connection to kill.
- `run_schema` ignores `Placement` (only SQLite's table rebuilds use it) and refuses `must_return_nothing`. Each statement is checked as a typed one is, all before the first runs.

---

### Task 7: Sessions, explorer model and the conformance suite

**Files:**
- Create: `crates/saveslot-pg/src/session/{embedded,duckdb}.rs`, `crates/saveslot-duckdb/src/{introspect,model}.rs`, `crates/saveslot-duckdb/tests/model.rs`
- Modify: `crates/saveslot-pg/src/{session,introspect,describe,model,load,tools}.rs`, `crates/saveslot-pg/src/session/sqlite.rs`, `crates/saveslot-pg/Cargo.toml` and `crates/saveslot-app/Cargo.toml` (feature `duckdb`, on by default), `crates/saveslot-conformance/src/lib.rs` and its tests

**Interfaces:**
- Produces in `saveslot-pg`:
  - `trait EmbeddedEngine: 'static`: the calls the serve loop and the explorer make, with the signatures both engines have (`ping` … `run_schema`, `list_databases` … `introspect_schema`), plus `enum_labels(&self, type_oid: u32) -> Result<Vec<String>, CoreError>` (empty for both; plan 2 offers DuckDB's labels)
  - `Command::Embedded(Box<dyn FnOnce(&mut dyn EmbeddedEngine) + Send>)`, `SessionHandle::on_embedded(…)`, `SessionHandle::is_embedded(&self) -> bool`
  - `Canceller::DuckDb(Arc<saveslot_duckdb::InterruptHandle>)`
- `Command::Sqlite` stays for backup and restore only.

- [x] **Step 1: Move the SQLite loop to `embedded.rs`** as `serve<E: EmbeddedEngine>`, and turn each shared `is_sqlite()` branch into `is_embedded()`. No behaviour changes. Run `cargo test -p saveslot-pg -p saveslot-conformance`. Expected: PASS as before.
- [x] **Step 2: Write the failing model tests**

```rust
#[test] fn attached_databases_are_databases_and_system_ones_are_left_out()
#[test] fn a_table_shows_columns_keys_checks_indexes_comments_and_generated_columns()
#[test] fn views_sequences_enums_and_macros_are_listed()
#[test] fn a_table_without_a_key_says_why_it_is_read_only()
#[test] fn every_schema_change_changes_the_fingerprint()
    // create, drop, rename, add column, comment, index, view, enum, macro; and not: insert, checkpoint, nextval
```

- [x] **Step 3: Implement introspection** from `duckdb_databases()`, `duckdb_schemas()`, `duckdb_tables()`, `duckdb_columns()`, `duckdb_constraints()`, `duckdb_indexes()`, `duckdb_views()`, `duckdb_sequences()`, `duckdb_types()` and `duckdb_functions()` (user macros as routines), always filtered by `database_name` and `NOT internal`. Identity comes from `resolve_row_identity` unchanged. The fingerprint is `1:` plus the `md5` of an ordered list of names, `sql`, comments, enum labels and macro bodies. It leaves out `estimated_size` and `last_value`. A catalog version number cannot be used: the table ids did not change on `ALTER TABLE` or `COMMENT` in the probe.
- [x] **Step 4: Connect DuckDB** in `connect_untracked`, on a thread named `saveslot-duckdb`. Without the feature: "This build of SaveSlot has no DuckDB support." `Command::Load` answers "Importing into DuckDB is not available yet" until plan 2.
- [x] **Step 5: Add DuckDB to `targets()`**, always on, in a temporary file, with `endless_query` `SELECT count(*) FROM range(1000000000000)`, `series` `SELECT g FROM range(1, n + 1) t(g)` and its type fixture. A test that needs a later plan uses `targets_skipping(&[EngineKind::DuckDb], "<feature> arrives in DuckDB plan N")`. Core connect, cancel, transaction, paging, edit, stream and introspection tests may not be skipped. `connect_read_only` covers a read-only session next to a writing one.
- [x] **Step 6: Run** `cargo test -p saveslot-conformance` twice, and the fingerprint harness (`--test fingerprint`). Expected: PASS; list every DuckDB skip in the task report.
- [x] **Step 7: Commit** `feat(duckdb): sessions, explorer model and conformance`

Decided while building it:
- No `enum_labels` on `EmbeddedEngine` yet: nothing would call it before plan 2. `load.rs` and `tools.rs` needed no change.
- A schema's tables are read in one pass (ADR-109 §16). Read table by table, 1,000 tables took 15 s; measured only up to 1,000.
- `saveslot-transfer` runs on `targets()` too. A script that continues after errors is now refused as one transaction where there are no savepoints, and `by` in the type fixture is quoted for DuckDB.
- Skipped on DuckDB, each with its reason printed. Plan 2: loading (conformance, import, copy into DuckDB, generated rows), client aggregates and number search (typed categories), enum labels. Plan 5: writing structure as SQL, drop with dependents. For good: column origins of a result, keyset pages from an index (DuckDB scans; paging itself is tested), table sizes, the shared `model_kinds` fixture (`saveslot-duckdb` tests its kinds).
- Introspection was not to be skipped, but view and sequence dependencies are not read, so the model test leaves that one assertion out. It moves to plan 5.

---

### Task 8: The connection form and a look in a real window

**Files:**
- Modify: `crates/saveslot-app/src/{form_model,connection_form,engine_icon,connect}.rs`, `crates/saveslot-app/assets/icons/{engine,pixel}/engine-duckdb.svg` (new), `crates/saveslot-app/src/ui_tests.rs`, `docs/user/connections.md`, `CHANGELOG.md`

**Interfaces:** Consumes `DuckDbSettings`, `DuckDbOpenMode`, `file_path()`.

- [x] **Step 1: Write the failing tests**: a DuckDB form builds a file profile and ignores the server fields; **In memory** hides the file field and saves no path; the four open modes round-trip; picking a file fills the empty name; UI test: connect to a temporary file, open a table, edit a cell, review, apply, and read the new value back.
- [x] **Step 2: Run** `cargo test -p saveslot-app duckdb`. Expected: FAIL.
- [x] **Step 3: Implement.** *Database type* gains **DuckDB file**. Open modes: *Read and write*, *Read only*, *Create if missing*, *In memory*. Under *In memory*: "The data is gone when you disconnect." File name hint: `database.duckdb`. The SQLite journal and foreign key fields stay hidden, by capability. The icon has a line and a pixel drawing (ADR-088) that pass the 3:1 palette test.
- [x] **Step 4: Check it in the running app**, in a light and a dark theme: create a file, run `CREATE TABLE`, browse, edit, cancel a long query, and open the same file in a second program to see the message. Say in the report what was not seen.
- [x] **Step 5: Run everything**: `cargo fmt --all`, clippy, `./scripts/check-deps.sh`, `cargo test --workspace` with the server variables set. Expected: PASS. Then `./scripts/trim-target.sh`.
- [x] **Step 6: Changelog**, under `Added`: "Open DuckDB files, or a DuckDB database in memory: browse, edit and query them." Under `### Internal`: the crate, the dependency, ADR-109 and the shared loop for embedded engines.
- [x] **Step 7: Commit** `feat(app): connect to DuckDB`

Decided while building it:
- The open mode is the form's own `FileMode`, and the offered modes come from the layout. `Capabilities::IN_MEMORY` and `EngineKind::default_file_name` keep the form from asking which engine it has.
- The third mode reads **Create the file if missing**, as for SQLite.
- Recent files are one list, so each engine's form filters it by extension (`.duckdb`/`.ddb` are DuckDB's, `.db` is both).
- The details panel showed a database in memory as a server; it now says "in memory". The empty start screen now names DuckDB. `connect.rs` needed no change.
- Step 4 was done on a macOS test build. Dark theme: the start screen, the DuckDB form and its four open modes, the **In memory** note, saving and connecting with a new file, `CREATE TABLE` and `INSERT`, the explorer picking up the table, its rows with types, NULLs and lists, editing and applying a cell, cancelling a long query, and a second copy refused while the first had the file open. Light theme: the connections list and details, and a query on a database in memory. Not seen: the form and the table editor in the light theme, Linux, Windows.
- Found and fixed in step 4, each with a test: Enter or F2 in a cell editor put the old value back (also in 0.10.0's code); a long connection error ran off the window; the status bar called a database in memory **Local file** (this last one not looked at again in the window).
- Found in step 4, for later plans: the editor marks DuckDB list literals (`['a']`, `[]`) as syntax errors though they run (plan 4); a query result from one table is read-only with the reason "no column comes from a table" (plan 2); the lock refusal is only shown under **Details** (plan 5).
- Step 5 ran without the server variables (none are set on this Mac): the server tests skipped.

---

## Spec coverage

| Spec item | Where |
|---|---|
| 19.1 S27, S28, ADR | Task 1 |
| 19.2 crate, shared `Database`, file lock message | Tasks 3, 7 |
| 19.2 open modes, extension policy | Task 4 |
| 19.2 cancel, timeouts, transactions, errors | Tasks 5, 6, 7 |
| 19.3 databases, introspection, identity, fingerprint | Task 7 |
| 19.4 / 19.5 / 19.6 | Plans 3 / 4 / 2 and 5 |
| Acceptance 1 (conformance) | Task 7 with named skips; no skips left after plan 5 |
| Acceptance 4 (lossless edits) | Task 6 in the driver, plan 2 in the grid |
| Acceptance 6 (no network) | Task 4; plans 2–5 add their features to that test |
| Acceptance 2, 3, 5 | Plans 4, 3, 5 |
| 21.3 (older versions stop, workspace leaves the source out) | Task 2 |
