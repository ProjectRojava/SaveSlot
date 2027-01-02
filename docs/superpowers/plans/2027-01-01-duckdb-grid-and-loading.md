# DuckDB grid and loading (Phase 19, plan 2 of 5) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** DuckDB values have types in the grid, nested values can be edited safely, and rows can be loaded into DuckDB.

**Architecture:** DuckDB reports every column's type as text (`HUGEINT`, `STRUCT(a INTEGER)`). `saveslot-core` reads that text into the existing `TypeCategory` and `TypeClass`, so the grid, aggregates, search and export work without engine branches in the UI. Checking a nested value and loading rows go through `SessionHandle`, as on the other engines.

**Tech Stack:** Rust 1.100 edition 2024, `duckdb` =1.20001.0 (DuckDB 2.0.1), Arrow 60.2.

**Spec:** [Phase 19](../../phases/v0.11/phase-19-duckdb.md), section 19.6 (grid, import, export). Builds on [plan 1](2026-12-30-duckdb-foundation.md) and [ADR-109](../../decisions/ADR-109-duckdb-engine.md).

## What the probe showed

Measured on 2027-01-01 on macOS arm64 with an in-memory database.

| Finding | Consequence |
|---|---|
| Result columns and `duckdb_columns()` name types the same way: `TIMESTAMP WITH TIME ZONE`, `DECIMAL(38,10)`, `ENUM('a', 'it''s', 'b\c')`, `INTEGER[]`, `VARCHAR[3]`, `MAP(VARCHAR, INTEGER)`. `type_oid` is always 0. | Types are read from the text (Task 1). |
| Floats print as `inf`, `-inf`, `nan`; old dates as `0044-03-15 (BC)`; intervals as `-10 months -3 days 04:05:06.789`. | The parsers learn these spellings (Task 1). |
| `sum` of a `DECIMAL` is exact at the column's scale; `avg` is a `DOUBLE`. | Aggregates already match; the test compares the average with a tolerance. |
| `editor_kind` treats a type named `BIT` as MySQL's `BIT(1)`, and reads enum labels with MySQL's backslash escapes. | Both are wrong for DuckDB (Task 1). |

## Owner decisions

The plan assumes the first answer. Neither blocks Task 1.

1. **DuckDB query results stay read-only**, with a reason that says DuckDB does not tell which table a column comes from (Task 3). The alternative is to work the table out from the parsed `SELECT`, which needs the dialect of plan 4.
2. **The Arrow path to Parquet is added only if it is measurably faster** than the text pipeline (Task 5).

## Global Constraints

- Edition 2024, MSRV 1.100; `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `./scripts/check-deps.sh` and `cargo test --workspace` pass.
- The UI branches on `Capabilities`, never on `EngineKind` (ADR-017).
- No `unwrap`/`expect`/failing indexing on user, file or server data.
- Values travel as text and DuckDB makes the text (ADR-003, ADR-109). No write may change a value the user did not change.
- DuckDB never downloads code. No test may reach the network.
- Only `phase19_` objects, in temporary folders, in tests.
- Work on the branch the checkout is on (`v0.11`), no worktrees. **Commit only when the owner has asked for commits**; otherwise skip the commit steps.
- Every task adds its `CHANGELOG.md` line. Run `./scripts/trim-target.sh` after each task.

## Review Focus

1. A `HUGEINT` or `UBIGINT` total too large for an exact decimal says so and never shows a wrong number (Task 1).
2. An enum label with a quote, a comma or a backslash is offered and written exactly (Task 1).
3. A `BIT` value keeps its leading zeros through an edit (Task 1).
4. A mistyped nested value is refused before it enters the pending changes, with DuckDB's reason (Task 2).
5. A load that fails part way leaves the table as it was before the batch (Task 4).

---

### Task 1: Typed values

**Files:**
- Modify: `crates/saveslot-core/src/value/category.rs` (DuckDB branch of `of_column`)
- Modify: `crates/saveslot-core/src/display.rs` (`classify`)
- Modify: `crates/saveslot-core/src/value/scalar.rs`, `value/interval.rs` (DuckDB's spellings)
- Modify: `crates/saveslot-core/src/value_edit.rs`, `crates/saveslot-core/src/duckdb.rs` (editor choice and enum labels)
- Modify: `crates/saveslot-app/src/data_tab/edit.rs`, `crates/saveslot-app/src/query_tab/result_edit.rs`, `crates/saveslot-conformance/tests/enum_labels.rs` (callers)
- Test: the modules above, `crates/saveslot-conformance/tests/{aggregates,data_search}.rs`, `crates/saveslot-transfer/src/format/parquet.rs`

**Interfaces:**
- Produces: `editor_kind(engine: EngineKind, class, category, type_name, enum_labels, value) -> EditorKind`
- Produces: `saveslot_core::duckdb::enum_labels(type_name: &str) -> Vec<String>` (empty unless the type is `ENUM(…)`)

Categories, by the whole type name; everything not listed is `Other`, nested types, `ENUM`, `BIT`, `UNION`, `VARIANT`, `TIMESTAMP_NS` and `TIME_NS` included:

| DuckDB type | Scalar |
|---|---|
| `BOOLEAN` | `Bool` |
| `TINYINT`, `SMALLINT`, `INTEGER`, `BIGINT`, `UTINYINT`, `USMALLINT`, `UINTEGER` | `Int` |
| `UBIGINT`, `HUGEINT`, `UHUGEINT`, `BIGNUM`, `DECIMAL(p,s)` | `Numeric` |
| `FLOAT`, `DOUBLE` | `Float32`, `Float64` |
| `VARCHAR`, `BLOB`, `UUID`, `JSON`, `INTERVAL`, `DATE`, `TIME` | `Text`, `Bytes`, `Uuid`, `Json`, `Interval`, `Date`, `Time` |
| `TIME WITH TIME ZONE` | `TimeTz` |
| `TIMESTAMP`, `TIMESTAMP_S`, `TIMESTAMP_MS` | `Timestamp` |
| `TIMESTAMP WITH TIME ZONE` | `TimestampTz` |

- [x] **Step 1: Write the failing tests** in `category.rs` (the table above, plus `DECIMAL(4,1)[]` → `Other`), `display.rs` (`HUGEINT`, `UBIGINT` → `Number`; `TIMESTAMP_NS` → `Timestamp`), `scalar.rs` and `interval.rs` (`inf`, `-inf`, `nan`, `(BC)`, `1 month`), `duckdb.rs` (`ENUM('a', 'it''s', 'b\c', 'd,e')` → four exact labels) and `value_edit.rs` (`BIT` on DuckDB is the text editor; on MySQL still `Bit`).
- [x] **Step 2: Run them and watch them fail.** `cargo test -p saveslot-core`
- [x] **Step 3: Implement.** `duckdb_category(type_name)` in `category.rs`; the new names in `classify`; the spellings in the parsers; `editor_kind` takes the engine and uses DuckDB's labels, never MySQL's `enum`/`bit` reading, for DuckDB.
- [x] **Step 4: Run them and watch them pass.** `cargo test -p saveslot-core`
- [x] **Step 5: Remove the DuckDB skips** "typed categories arrive in DuckDB plan 2" in `aggregates.rs` (average compared with a tolerance, as for SQLite) and `data_search.rs`, and add a Parquet writer test with DuckDB column types (`BIGINT`, `DOUBLE`, `DATE`, `TIMESTAMP`, `BLOB` typed; `HUGEINT` text).
- [x] **Step 6: Run** `cargo test --workspace`, clippy, fmt, `check-deps.sh`. Add the `CHANGELOG.md` line.
- [x] **Step 7: Commit** `feat(duckdb): typed values in the grid`

### Task 2: Nested values in the value editor

**Files:**
- Modify: `crates/saveslot-core/src/value_edit.rs` (`EditorKind::Nested`), `crates/saveslot-core/src/sql.rs` (`Dialect`)
- Modify: `crates/saveslot-app/src/value_editor.rs`, `crates/saveslot-app/src/data_tab/edit.rs`
- Test: `value_edit.rs`, `crates/saveslot-app/src/edit_ui_tests.rs`, `crates/saveslot-duckdb/tests/values.rs`

**Interfaces:**
- Produces: `Dialect::cast_check_sql(&self, type_name: &str) -> Option<String>`: `SELECT CAST($1 AS <type>)` for a DuckDB `LIST`, `ARRAY`, `STRUCT` or `MAP` type, `None` otherwise.
- Consumes: Task 1's `editor_kind(engine, …)`.

- [x] **Step 1: Failing tests:** a nested type opens `EditorKind::Nested`; saving `[1, 'x']` into an `INTEGER[]` cell keeps the dialog open with DuckDB's message and adds no pending change; saving `[1, 2]` adds one; `NULL` needs no check.
- [x] **Step 2: Run them and watch them fail.**
- [x] **Step 3: Implement.** The editor runs the check through `SessionHandle::query_params` before it calls `on_save`. Inline editing of a nested cell goes to the dialog, so that nothing skips the check.
- [x] **Step 4: Run them and watch them pass**, then the full checks and the `CHANGELOG.md` line.
- [x] **Step 5: Commit** `feat(app): edit DuckDB nested values`

### Task 3: Why a query result is read-only

**Files:**
- Modify: `crates/saveslot-core/src/engine.rs` (`Capabilities::COLUMN_ORIGINS`), `crates/saveslot-core/src/result_edit.rs`
- Modify: `crates/saveslot-app/src/query_tab/result_edit.rs`, `locales/en-US.ftl`
- Test: `result_edit.rs`, `crates/saveslot-app/src/result_edit_ui_tests.rs`

**Interfaces:**
- Produces: `Capabilities::COLUMN_ORIGINS` (every engine but DuckDB); `NotEditable::OriginsUnknown`.

- [x] **Step 1: Failing tests:** on DuckDB a single-table `SELECT` gives `OriginsUnknown`; a join still gives `Join`.
- [x] **Step 2: Run them and watch them fail.**
- [x] **Step 3: Implement.** Copy: "DuckDB does not say which table a result column comes from. Edit the rows in the table's data view."
- [x] **Step 4: Run them and watch them pass**, then the full checks and the `CHANGELOG.md` line.
- [x] **Step 5: Commit** `fix(app): say why a DuckDB result is read-only`

### Task 4: Loading rows

**Files:**
- Create: `crates/saveslot-duckdb/src/load.rs`
- Modify: `crates/saveslot-core/src/load.rs` (`LoadPath::Appender`), `crates/saveslot-core/src/engine.rs`, `crates/saveslot-pg/src/session/duckdb.rs`
- Test: `crates/saveslot-duckdb/tests/load.rs`, `crates/saveslot-conformance/tests/load.rs`

**Interfaces:**
- Produces: `saveslot_duckdb::Engine::load_rows(&mut self, spec, rows) -> Result<(), CoreError>`, shaped like `saveslot_sqlite`'s.

- [x] **Step 1: Probe** whether the appender casts text into every column type, nested ones included. If it does not, append into a temporary `VARCHAR` table and `INSERT … SELECT CAST(…)` in one transaction. Record which in this plan.
**Probe result:** the appender casts text into nested types, `BLOB`, `BOOLEAN` and `BIT`, but not into `INTERVAL` ("Unimplemented type for cast"). So batches go through a temporary `VARCHAR` table and `INSERT … SELECT`. After a failed statement DuckDB aborts the transaction, and `COMMIT` then reports success and saves nothing.

**Done differently:** no `LoadPath::Appender` and no change to `engine.rs`: the DuckDB engine does its own loading and nothing would read the variant. `load_rows` has SQLite's signature (target, rows, stop at the first) and returns a `BatchReport`. The `saveslot-transfer` tests also skipped DuckDB and no longer do; only their skip-a-row parts stay off it.

- [x] **Step 2: Failing tests:** rows of every type from `values.rs` load and read back equal; a bad value names its row and column and leaves the table unchanged; a read-only session refuses before writing; "skip bad rows" is refused with its reason, as there are no savepoints.
- [x] **Step 3: Run them and watch them fail.**
- [x] **Step 4: Implement** the engine's load and `serve_load`, and remove the `DUCKDB_LOADS` skip, naming any test that stays skipped and why.
**Step 5:** a CSV was imported in a real window into a new DuckDB table. With "skip bad rows" chosen the load is refused; the window showed the refusal naming an option that does not exist, now fixed.

- [x] **Step 5: Run** the full checks; in a real window, import a CSV into a DuckDB table. Add the `CHANGELOG.md` line.
- [x] **Step 6: Commit** `feat(duckdb): load rows with the appender`

### Task 5: Parquet from Arrow batches

**Files:**
- Modify: this plan (the measurement); `crates/saveslot-duckdb/src/lib.rs` and `crates/saveslot-transfer/src/pipeline.rs` only if the path is adopted.

- [ ] **Step 1: Measure** a 5 million row, 10 column export both ways in a release build: time and peak memory.
- [ ] **Step 2: Decide** (owner decision 2). If Arrow is less than twice as fast, record the numbers here and stop.
- [ ] **Step 3: Otherwise** plan the path as its own steps here, with a test that both paths write the same values.

## Spec coverage

| Spec item (19.6) | Where |
|---|---|
| Nested values, compact text and JSON-style editor, server-side cast | Task 2 |
| Typed categories, enum labels, aggregates | Task 1 |
| Import through the existing pipeline, appender | Task 4 |
| Parquet export from Arrow | Task 5 |
| Type mapper, dump/restore, DDL, explain | Plan 5 |
