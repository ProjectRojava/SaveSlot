# Operation Timings Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Time every database operation, keep the last 200 in memory, show the latest in the status bar, and list them in a popover.

**Architecture:** Pure record/log types live in `saveslot-core::timing`. `saveslot-pg` times each `SessionHandle` command from queueing to answer (stream and load to their end), plus connect, and hands an `OpRecord` to a sink installed on the `DriverRuntime`. The app installs the sink, which forwards records over a `futures-channel` to a global `OpLogView` entity. That entity renders the status bar item and its popover.

**Tech Stack:** Rust 2024, GPUI + gpui-kit `=0.12.0` (`popover`), tokio (inside `saveslot-pg` only), `futures-channel` (already in `saveslot-app`).

**Spec:** `docs/superpowers/specs/2026-12-17-operation-timings-design.md`

## Global Constraints

- No statement text with values, bind parameters or row data in any record: target is a label (table or schema name) or the statement's first keyword only.
- `saveslot-app` must not depend on tokio; `./scripts/check-deps.sh` must pass.
- The UI never branches on `EngineKind`.
- Durations are wall-clock from queueing to answer (stream/load: to their end).
- Keep 200 entries; slow means ≥ 1 s (amber); failed is red.
- Background (pings, schema re-checks, grid prefetch) is logged but never becomes the status bar item.
- UI copy is sentence case, in `crates/saveslot-app/locales/en-US.ftl`.
- `CHANGELOG.md` updated; ADR-079 written; CLAUDE.md "next free number" becomes ADR-080; `docs/user/interface.md` updated.
- fmt, `cargo clippy --workspace --all-targets -- -D warnings`, full `cargo test --workspace` with the test server env vars. Do not commit unless the owner asks.

## Review Focus

- A statement starting with a comment (`/* x */ select …`, `-- x\nupdate …`) must still show `SELECT`/`UPDATE`, not the comment. Pinned in Task 1.
- A query whose SQL has a string literal with a secret (`SELECT 'hunter2'`) must record only `SELECT`. Pinned in Task 2.
- A stream dropped before it finishes (a cancelled export) must still produce one record, marked failed, and never two. Pinned in Task 2.
- A burst of background pings or prefetches after a user action must not replace the status bar item. Pinned in Task 1 (`latest_foreground`) and Task 3.
- The status bar must not redraw per record when nothing visible changed: record arrival notifies only the `OpLogView` entity. Checked in Task 3 review, no test.

---

### Task 1: Pure timing types in `saveslot-core`

**Files:**
- Create: `crates/saveslot-core/src/timing.rs`
- Modify: `crates/saveslot-core/src/lib.rs` (`pub mod timing;`)
- Modify: `crates/saveslot-app/src/workspace/status_bar.rs` (replace `latency_label` with `saveslot_core::timing::duration_label`; move its test into `timing.rs`)

**Interfaces:**
- Produces:
  - `pub enum OpKind { Connect, Ping, Statement, Query, PageFetch, ApplyChanges, SchemaChange, SchemaLoad, Stream, Load, SqliteJob }` (`Debug, Clone, Copy, PartialEq, Eq`)
  - `pub struct OpRecord { pub kind: OpKind, pub connection: Arc<str>, pub target: Option<Arc<str>>, pub finished: SystemTime, pub elapsed: Duration, pub ok: bool, pub background: bool }` (`Debug, Clone`)
  - `pub const KEEP: usize = 200;` `pub const SLOW: Duration = Duration::from_secs(1);`
  - `pub struct OpLog` (`Default`): `push(&mut self, r: OpRecord)`, `clear(&mut self)`, `newest_first(&self) -> impl Iterator<Item = &OpRecord>`, `latest_foreground(&self) -> Option<&OpRecord>`, `len(&self) -> usize`
  - `pub fn first_keyword(sql: &str) -> Option<String>`: the first keyword token from `crate::tokenize`, upper-cased; `None` for empty or comment-only text
  - `pub fn duration_label(d: Duration) -> String`: `<1 ms`, `42 ms`, `1.3 s` (the current `latency_label` rules)

- [ ] **Step 1: Write failing tests in `timing.rs`**
  - `the_log_keeps_the_newest_two_hundred`: push 205 records with elapsed 0..205 ms; `len() == 200`; `newest_first().next().elapsed == 204 ms`; the last item is 5 ms.
  - `background_records_never_become_the_latest_foreground`: push foreground A, then background B and C; `latest_foreground()` is A.
  - `clearing_empties_the_log`.
  - `the_first_keyword_skips_comments_and_ignores_literals`: `"/* x */ select 'a'"` → `Some("SELECT")`; `"-- c\nupdate t set a=1"` → `Some("UPDATE")`; `"  "` → `None`; `"-- only"` → `None`; `"'hunter2'"` → `None`.
  - `durations_read_in_milliseconds_then_seconds`: `0 µs`→`<1 ms`, `38 ms`→`38 ms`, `1250 ms`→`1.3 s`.
- [ ] **Step 2: Run** `cargo test -p saveslot-core timing::` and expect compile failure.
- [ ] **Step 3: Implement** the types above. `OpLog` is a `VecDeque` popped from the front past `KEEP`.
- [ ] **Step 4: Replace** `latency_label` in `status_bar.rs` with `duration_label`. Delete the old function and its test.
- [ ] **Step 5: Run** `cargo test -p saveslot-core timing::` and `cargo test -p saveslot-app status_bar` and expect them to PASS.

### Task 2: Timing hook in `saveslot-pg`

**Files:**
- Modify: `crates/saveslot-pg/src/runtime.rs` (sink storage)
- Modify: `crates/saveslot-pg/src/session.rs` (handle fields, wrappers, connect, `RowStream` guard, `labelled`/`background`)
- Modify: `crates/saveslot-pg/src/session/sqlite.rs` (SQLite job send path timed as `SqliteJob`)
- Modify: `crates/saveslot-pg/src/load.rs` (`Loader` guard: record on `finish`, or on drop as failed)
- Modify: `crates/saveslot-pg/src/introspect.rs` (`fetch_page`, `fetch_keyset_page` use `self.labelled(OpKind::PageFetch, Some(&req.table.to_string()))`)
- Modify: `crates/saveslot-pg/src/model.rs`, `pipeline.rs`, `describe.rs` (`introspect_schema`, `introspect_shared`, `introspect_database`, `describe_table` label `OpKind::SchemaLoad` with the schema or table name)
- Modify: `crates/saveslot-pg/src/lib.rs` (re-export `TimingSink`)
- Test: `crates/saveslot-pg/src/session.rs` `#[cfg(test)]` module, or the crate's existing SQLite-backed test file

**Interfaces:**
- Consumes: Task 1 `OpKind`, `OpRecord`, `first_keyword`.
- Produces:
  - `pub type TimingSink = Arc<dyn Fn(OpRecord) + Send + Sync>;`
  - `DriverRuntime::set_timing_sink(&self, sink: TimingSink)`, stored behind a `Mutex<Option<TimingSink>>`. Sessions copy it when created (`connect`, `connect_sqlite`, `fake`), so sessions opened before the call are untimed.
  - `SessionHandle::labelled(&self, kind: OpKind, target: Option<&str>) -> SessionHandle`: a clone whose commands record as `kind`/`target`. It keeps any `background` flag already set.
  - `SessionHandle::background(&self) -> SessionHandle`: a clone whose records are `background: true`.
  - Unlabelled commands record as: `Exec`→`Statement`, `Query`/`Params`/`Sleep`→`Query`, `Apply`→`ApplyChanges`, `RunSchema`→`SchemaChange`, `Stream`→`Stream`, `Load`→`Load`, `Ping`→`Ping` (always background), `Sqlite`→`SqliteJob`. The target is `first_keyword(sql)` where there is SQL.
  - `connection` is the profile's name (`"fake"` for fake sessions). `SessionHandle::connect` records one `Connect` record, ok or failed, with no target.
- [ ] **Step 1: Write failing tests** (SQLite in-memory profile, so they always run), each installing a sink that pushes into an `Arc<Mutex<Vec<OpRecord>>>`:
  - `a_query_is_recorded_with_its_first_keyword_and_no_values`: `query("SELECT 'hunter2'", 10)` → one record, `kind == Query`, `target == Some("SELECT")`, `ok`, and no field contains `hunter2`.
  - `a_failed_statement_is_recorded_as_failed`: `execute("select * from no_such_table", ..)` → `kind == Statement`, `!ok`.
  - `a_labelled_handle_records_its_label_and_background_flag`: `s.background().labelled(OpKind::PageFetch, Some("main.t")).query(..)` → `PageFetch`, `Some("main.t")`, `background`.
  - `connecting_is_recorded`: the connect itself yields one `Connect` record with `ok`.
  - `a_stream_dropped_before_its_end_is_recorded_once_as_failed`: start a `stream` of `WITH RECURSIVE` 100k rows with `batch_rows = 10`, read one batch, drop it, wait briefly → exactly one `Stream` record, `!ok`. A second test reads to `Done` → one record with `ok`.
  - `a_ping_is_background`.
- [ ] **Step 2: Run** `cargo test -p saveslot-pg timing` and expect FAIL.
- [ ] **Step 3: Implement.** Add a private `async fn timed<T>(&self, default: OpKind, sql: Option<&str>, fut) -> T` with an `ok` predicate, used by `ping`, `query_timeout`, `execute_bound` (ok = no error in `ExecResult`), `apply`, `run_schema`, `query_params`, `sleep` and the SQLite job send. `RowStream` and `Loader` carry an `Option<Timer>` that records on terminal event, `finish`, or `Drop`, whichever comes first, exactly once. Records cost one sink call. No `tracing` per row.
- [ ] **Step 4: Run** `cargo test -p saveslot-pg timing` and `cargo test -p saveslot-conformance` and expect them to PASS (conformance needs the PG and CRDB env vars to cover those engines).

### Task 3: Status bar item and popover in `saveslot-app`

**Files:**
- Create: `crates/saveslot-app/src/op_log.rs`
- Modify: `crates/saveslot-app/src/main.rs` (`mod op_log;`, call `op_log::install(&runtime, cx)` where `ResourceMonitor` is set up)
- Modify: `crates/saveslot-app/src/ui_tests.rs` (call `op_log::install` in the shared test setup so UI tests see records)
- Modify: `crates/saveslot-app/src/workspace/status_bar.rs` (push `OpLogView::global(cx)` into `right` just before `ResourceMonitor`)
- Modify: `crates/saveslot-app/src/grid/paged.rs` (`spawn_fetch`: use `session.background()` when the page is not on screen; compute on-screen as `load_page` does)
- Modify: `crates/saveslot-app/src/profile_connections/model.rs` (the timed schema re-check uses `session.background()`)
- Modify: `crates/saveslot-app/locales/en-US.ftl`
- Test: `crates/saveslot-app/src/op_log.rs` `#[cfg(test)]` (pure text) and a UI test in `crates/saveslot-app/src/data_ui_tests.rs`

**Interfaces:**
- Consumes: Task 1 types, Task 2 `DriverRuntime::set_timing_sink`.
- Produces:
  - `pub fn install(runtime: &DriverRuntime, cx: &mut App)`: creates the global, sets a sink that `unbounded_send`s to the entity's channel and logs `tracing::debug!(target: "saveslot::timing", kind, ms, ok)`, and spawns the drain loop. The loop pushes into `OpLog` and `cx.notify()`s once per drained batch.
  - `pub struct OpLogView { log: OpLog, .. }`: `global(cx: &mut App) -> Entity<Self>`, `clear(&mut self, cx)`, and `Render`.
  - `#[cfg(test)] pub fn entries_for_test(&self) -> Vec<(OpKind, Option<String>, bool, bool)>`, giving `(kind, target, ok, background)` newest first.
  - `fn kind_label(kind: OpKind) -> String` via `t!` keys `op-connect`, `op-ping`, `op-statement`, `op-query`, `op-page-fetch`, `op-apply-changes`, `op-schema-change`, `op-schema-load`, `op-stream`, `op-load`, `op-sqlite-job`.
- Exact copy (en-US):
  - Item: `{kind} · {duration}` with a timer icon (`IconName::Timer`, or `Clock` if the kit lacks it). It is hidden when no foreground record exists.
  - Item tooltip `op-log-tip`: `How long the last database operation took. Click for the recent ones.`
  - Popover title `op-log-title`: `Recent database operations`. Button `op-log-clear`: `Clear`. Empty state `op-log-empty`: `Nothing has run yet.`
  - Row: local time `HH:MM:SS`, kind label, connection, target, `duration_label`. Amber (`theme.yellow`) when `elapsed >= SLOW`; red (`theme.danger`) with an `x` icon when `!ok`. Background rows are muted.
- [ ] **Step 1: Write failing UI tests** in `data_ui_tests.rs` (PG + CRDB through the existing two-server helper, and SQLite):
  - `opening_a_table_shows_a_page_fetch_in_the_status_bar`: open a `phase_optiming_` table. `entries_for_test()` contains a `PageFetch` with `ok` and a target naming the table. The status item text (read via the view's accessor) starts with the page-fetch label.
  - `scrolling_prefetches_are_logged_but_do_not_replace_the_status_item`: with a table larger than 3 pages, run a console `SELECT 1`, then scroll so prefetches fire. The item still shows `Statement`, and the log has background `PageFetch` entries.
  - `clearing_the_operation_log_empties_it`.
- [ ] **Step 2: Run** `cargo test -p saveslot-app -- opening_a_table_shows scrolling_prefetches clearing_the_operation` and expect FAIL.
- [ ] **Step 3: Implement** `op_log.rs`, the status bar item and popover (gpui-kit `popover::Popover` anchored to the item, max height ~360 px, scrollable), the `.ftl` keys, and the two `background()` call sites.
- [ ] **Step 4: Run** the three tests and expect them to PASS. Then run `cargo test -p saveslot-app -- --test-threads=4` and expect it all to PASS.

### Task 4: Docs, ADR and full verification

**Files:**
- Create: `docs/decisions/ADR-079-operation-timings.md`. It covers timing at the session queue vs. call sites; queue-to-answer wall-clock; the no-values rule (first keyword only); in-memory only, 200 entries; and background records not replacing the item.
- Modify: `CLAUDE.md` (next free number: ADR-080)
- Modify: `docs/user/interface.md` (a status bar bullet for **Last operation** before CPU and memory: what it shows, the popover, the amber and red rules, background work, and that it is cleared on quit and never saved)
- Modify: `CHANGELOG.md` under `## [Unreleased]`:
  - `### Added`: "The status bar shows how long the last database operation took; click it to see the last 200 (statements, page loads, applying changes, schema loads, exports, imports, connecting), with slow ones in amber and failed ones in red. Nothing is saved to disk."
  - `### Internal`: "`saveslot-core::timing` (`OpRecord`, `OpLog`), a timing sink on `DriverRuntime` that times every session command, and ADR-079."

- [ ] **Step 1: Write** the ADR, the doc, the changelog and the CLAUDE.md number.
- [ ] **Step 2: Run** `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `./scripts/check-deps.sh`, and `cargo test --workspace -- --test-threads=4` with `SAVESLOT_TEST_PG_URL` and `SAVESLOT_TEST_CRDB_URL` exported. Expect all clean or passing. Re-run `saveslot-app` once more, since it is async and UI.
- [ ] **Step 3: Report** what was not seen in a real window: the popover look and the item placement.
