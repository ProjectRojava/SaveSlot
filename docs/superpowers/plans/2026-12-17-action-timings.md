# Action Timings Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The status bar shows the summed time of the last user action, and clicking it lists the action's steps.

**Architecture:** The app creates an `ActionTag` at each gesture and does that gesture's work on `SessionHandle::in_action(&tag)`. Records carry the tag, and `OpLog` groups records into entries by tag. Each command carries a start mark that the session actor sets on dequeue, so every step is timed from the start of its work.

**Tech Stack:** Rust 2024, GPUI + gpui-kit 0.12, tokio inside `saveslot-pg` only.

**Spec:** `docs/superpowers/specs/2026-12-17-action-timings-design.md`

## Global Constraints

- `saveslot-app` gets no tokio dependency and no branching on `EngineKind`; `check-deps.sh` must pass.
- No statement values in records; `first_keyword` stays the only text taken from SQL.
- At most one redraw per inbox batch: the inbox and bell stay as they are.
- The log keeps 200 entries (`KEEP`); an entry keeps 100 steps (`STEP_KEEP`).
- A scroll gap of 500 ms (`SCROLL_GAP`) starts a new `Scroll` action.
- `CHANGELOG.md` gets lines under `Added` (user-visible) and `### Internal`, plus ADR-080. `CLAUDE.md` moves the next free ADR number to ADR-081.

## Review Focus

- A late step that arrives after its action was evicted must not panic or sit out of order. It is inserted by id and dropped when it is the oldest.
- A script of thousands of statements must keep at most 100 steps in memory while the total still counts every step.
- A step whose command never started (cancelled while queued) is timed from the call and never reports zero or a negative time.
- Background work (pings, auto-refresh, completion lookups) never replaces the status item, even while an action is running.
- A tagged clone must not leak its tag into later, unrelated work: the data tab's long-lived session stays untagged.

---

### Task 1: Core: tags, records and the grouped log

**Files:** Modify `crates/saveslot-core/src/timing.rs`.

**Interfaces (produces):**
- `pub struct ActionTag { pub id: u64, pub name: Arc<str> }`, which is `Clone`, `Debug` and `PartialEq`. It is made with `ActionTag::new(name: impl Into<Arc<str>>) -> Self`.
- `pub fn next_id() -> u64`, a process-wide `AtomicU64` counter.
- `OpRecord.action: Option<ActionTag>`.
- `pub struct LogEntry` with:
  - `id: u64`
  - `action: Option<Arc<str>>`
  - `steps: Vec<OpRecord>`
  - `more: usize`
  - `total: Duration`
  - `ok: bool`
  - `background: bool`
- `LogEntry::first() -> &OpRecord`.
- `OpLog` methods: `push(OpRecord)`, `clear()`, `newest_first() -> impl Iterator<Item=&LogEntry>`, `latest_foreground() -> Option<&LogEntry>`, `len()` and `is_empty()`. `len()` counts entries.
- Consts `KEEP = 200` and `STEP_KEEP = 100`.

- [ ] Tests, written first, in `timing.rs`. Watch them fail:
  - `steps_of_one_action_add_up_in_one_entry`: three records with one tag (10, 20 and 30 ms) give one entry with total 60 ms and three steps.
  - `unmarked_records_are_entries_of_their_own`.
  - `a_late_step_joins_its_action_even_after_newer_entries`: tag A, then a single record, then A again. The result is two entries, A holds two steps, and A stays older.
  - `an_action_keeps_its_first_hundred_steps_and_counts_the_rest`: 150 steps give `steps.len() == 100`, `more == 50`, and a total over all 150.
  - `a_failed_step_fails_the_action`.
  - `actions_are_never_background_and_background_singles_never_lead`.
  - `the_log_keeps_the_newest_two_hundred_entries`, which adapts the existing test.
- [ ] Implement, keeping the entries in a `VecDeque` sorted by id:
  - Find an action's entry by scanning from the back. When it is not found, insert it at `partition_point`.
  - Pop from the front beyond `KEEP`.
- [ ] `cargo test -p saveslot-core timing` passes.

### Task 2: Driver: action tags and start-of-work timing

**Files:**
- Modify `crates/saveslot-pg/src/timing.rs`.
- Modify `session.rs`, `session/sqlite.rs`, `introspect.rs`, `model.rs`, `pipeline.rs`, `describe.rs` and `load.rs`.
- Test: `crates/saveslot-pg/tests/timing.rs`.

**Interfaces (produces):**
- `pub(crate) type Mark = Arc<OnceLock<Instant>>`.
- `struct Envelope { cmd: Command, started: Option<Mark> }`. The command channel carries envelopes, and every actor calls `get_or_init(Instant::now)` on dequeue.
- `Timing` gains `action: Option<ActionTag>` and `mark: Option<Mark>`. `mark` is set on `untimed()` clones and shared by their commands.
- `Timer` holds its `Mark`. Elapsed runs from `mark.get()`, or from the timer's creation when the command never started.
- `pub fn in_action(&self, tag: &ActionTag) -> Self`.
- `pub async fn connect_in(rt, profile, password, action: Option<&ActionTag>) -> Result<Self, CoreError>`. `connect` calls it with `None`.
- `as_one(kind, target, quiet: &SessionHandle, fut)` uses `quiet`'s mark.
- `timed(kind, sql, ok, |mark| fut)`: the closure gets the mark to attach to the send.

- [ ] Tests, written first. Watch them fail:
  - `a_tagged_clone_reports_its_action`: run a query on `s.in_action(&tag)`; the record carries `tag.id`, and a query on `s` afterwards carries none.
  - `a_queued_command_is_timed_from_its_start`: on a SQLite session, start two queries at once, the first being `WITH RECURSIVE` busy work of about 200 ms. The second record's elapsed is under the first's, which shows its queue wait is excluded.
  - `connect_in_tags_the_connect`.
  - The existing timing tests still pass.
- [ ] Implement. Ping keeps being background unless tagged.
- [ ] `cargo test -p saveslot-pg --test timing` passes, and so does the conformance suite.

### Task 3: App: the status item and popover show actions

**Files:** Modify `crates/saveslot-app/src/op_log.rs` and `locales/en-US.ftl`.

**Interfaces (produces):**
- `status_text(&LogEntry) -> String`: `"{name} · {total}"` for an action, `"{kind} · {elapsed}"` for a single record.
- `entries_for_test() -> Vec<(Option<String> /*action*/, Vec<(OpKind, Option<String>)> /*steps*/, bool /*ok*/)>`.
- `status_text_for_test()`.
- The popover shows entry rows:
  - clock, name (or kind), connection, total;
  - a chevron on actions;
  - the newest action expanded, with indented step rows (kind, target, time);
  - "and N more" when `more > 0`.
- Clicking a row toggles it. The state is `open: Open { Newest, Id(u64), Closed }`.
- New keys `op-more` and `action-*` (Task 4 adds its own).

- [ ] Unit test `the_status_text_of_an_action_is_its_name_and_total`. Watch it fail, then implement.

### Task 4: Table tab: open, scroll, sort, filter, refresh

**Files:**
- Modify `data_tab.rs` and `grid/paged.rs`.
- Modify `data_ui_tests.rs`: update the two existing op-log tests.

**Interfaces:**
- `PagedTableDelegate.action: Option<(ActionTag, Instant)>`.
- `fn begin_action(&mut self, tag: ActionTag)`.
- `fn fetch_action(&mut self) -> ActionTag`: reuses the current tag while `loading` is non-empty or the last activity was under `SCROLL_GAP` ago; otherwise it makes a new `Scroll {table}` tag.
- `spawn_fetch` loses `background`, and `on_page` refreshes the activity time.
- `TableTab::init` makes `Open {schema.table}`, runs `connect_in` with it, and does the rest of init on `session.in_action`. It hands the tag to the delegate for its first pages.

- [ ] Tests, written first. Watch them fail:
  - `opening_a_table_is_one_action_with_its_steps`, on PG and CRDB. The status text starts with `Open public.big`, and the steps include `Connect`, `PageFetch` and `SchemaLoad`.
  - `scrolling_is_its_own_action`: after a scroll to the end, the newest entry is `Scroll public.big` with `PageFetch` steps.
  - `sorting_is_its_own_action`.
- [ ] Implement, then run `cargo test -p saveslot-app data_ui` with the env vars.

### Task 5: Mark the remaining catalog

For each place in the spec's catalog:
1. Find the gesture handler.
2. Create `ActionTag::new(t!("action-…", …))`.
3. Run its database work on `session.in_action(&tag)`.

Use `connect_in` where the action opens a session. Add one UI test per area where a UI harness exists:
- apply changes;
- run script;
- connect profile;
- a dialog (drop);
- export.

Each test asserts the newest entry's name and that it has more than zero steps. Places without a test harness are listed as unverified.

### Task 6: Docs and verification

- ADR-080, `docs/user/interface.md` (status bar item), `CHANGELOG.md`, and `CLAUDE.md` set to ADR-081.
- `cargo fmt --all`, clippy with `-D warnings`, `check-deps`, and the full workspace tests (PG and CRDB) run twice for the app suite.
- One fresh-context review of the diff.
