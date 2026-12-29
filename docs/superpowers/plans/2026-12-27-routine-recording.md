# Recording a PL/pgSQL Run Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Record one run of a PL/pgSQL routine on PostgreSQL and step through it forwards and backwards, with nothing to install and nothing left behind on the server.

**Architecture:** `saveslot-lang` finds the steps of a body and writes the copy that reports them. `saveslot-core` turns the reports into a recording and holds the stepping rules. `saveslot-pg` looks up routines and does the run on a connection of its own that can only roll back. `saveslot-app` has the start dialog and the recording tab.

**Tech Stack:** Rust 2024, GPUI Kit `=0.12.0`, tokio (only in `saveslot-pg`), `serde_json` with its `raw_value` feature in `saveslot-core`. No new dependency.

**Spec:** `docs/superpowers/specs/2026-12-27-routine-recording-design.md`

## Global Constraints

- CLAUDE.md applies: no `unwrap`/`expect`/failing index on server or user data, no blocking work on the main thread, texts in `en-US.ftl` in sentence case, unused code deleted. The UI asks `Capabilities::ROUTINES | TRANSACTIONAL_DDL`, never the engine.
- **Every run ends in `ROLLBACK` or a closed connection.** `saveslot-pg/src/record.rs` never sends `COMMIT`, and never sends text of the user or of a routine through the simple protocol, which would accept a second statement.
- Never a console's session or the pooled one for the run. A read-only profile is refused before connecting.
- **When in doubt, do not record.** A body that is not understood is left out with a reason. A value, line or caller is never guessed.
- Limits: 50 routines, 10,000 steps, 64 MiB of messages, 1,000 characters a value, 10,000 characters a message of the function's own, 1,000 rows of the result.
- Values are in memory only: not in the log, the history or `saveslot.db`.
- Test objects are prefixed `phase17l_` and dropped afterwards. Work on `v0.10` in this checkout, no worktree. No commits: a task ends with its tests green. `CHANGELOG.md` changes in the same task as the code.
- Run independent test suites side by side after one shared build.

## Decided while planning

Everything here about the server was tried on PostgreSQL 15 and 18.

- **`to_json`, not `to_jsonb` as the design has it.** `to_jsonb` fails on a `json` value with `\u0000`, and the run would fail with it.
- **Names are always written in quotes**, folded as the server folds them. Without quotes, a variable called `user` shows the name of the login.
- **Values are sent in groups of 90,** since a function takes 100 arguments at most: `json_build_array(<step>, json_build_array(…), json_build_array(…))`.
- **Numbers keep all their digits.** A record's fields are cut from the server's text; reading them as numbers would round them.
- **The end of a routine is reported in front of its `EXCEPTION`, of each later `WHEN` and of its `END`.** Only in front of `END`, it would belong to the last handler. The step's line is always that of `END`.
- **A call is known by its first step.** The first statement of a body runs once in each call, so a report of it starts a new call. That tells `f(1) + f(2)` apart. A routine that calls another while its variables are set up appears as the caller before its own first step.
- **Signatures are compared without the schemas,** because the server leaves out a schema that is in the search path at that moment. If two routines fit, the one that is on the stack is meant.
- **The statement goes through the extended protocol,** where the server itself refuses a second statement. `PREPARE TRANSACTION` is refused before the run, since a server that allows it would keep the copies.
- **No parallel workers in the run** (`SET LOCAL max_parallel_workers_per_gather = 0`): their messages would arrive out of order.
- **Unnamed parameters:** the reader takes `integer DEFAULT 5` and `app.kind` for a parameter called `integer` or `app`. Task 1 corrects that, and the `#variable_conflict` line, which the editor underlines today as an error.
- **Record again opens the start dialog as it was last filled in,** so that production asks every time. It takes the text in the editor if that tab is still open.

## Review Focus

1. A user statement that ends the transaction in some way: `COMMIT`, `PREPARE TRANSACTION`, `CALL` of a procedure that commits, two statements in one, a string that ends elsewhere with `standard_conforming_strings = off`. The function's text and the data stay as they were (Task 4).
2. Variables called `user`, `order`, `Total` and `total`, one that hides another, a parameter without a name beside an `OUT` one: each shows its own value (Tasks 1, 4).
3. Recursion, two calls in one line, an error caught two calls further up, a trigger that fires in a call: the stack and **Over** are right (Tasks 2, 4).
4. A function that catches every error, `query_canceled` included, in an endless loop: **Cancel** still ends the run, and SaveSlot shows what it has (Task 4).
5. Closing the tab, disconnecting or quitting during a run: no session is left on the server (Tasks 4, 6).

---

### Task 1: The steps of a body, and the copy that reports them

**Files:** create `crates/saveslot-core/src/recording.rs`, `crates/saveslot-lang/src/recording.rs`; modify `crates/saveslot-lang/src/plpgsql.rs`, both `lib.rs`

**Interfaces — produces:**

```rust
// saveslot_core::recording
pub struct Step {
    pub range: Range<usize>,      // in the routine's text; the first word of the statement to its end
    pub line: u32,                // of the routine's text, from 1
    pub body_line: u32,           // as the server counts: from 1, right after the opening quote
    pub variables: Vec<String>,   // as shown: `total`, `"Total"`, `$1`, `NEW`
    pub kind: StepKind,           // First, Statement, End
}
// saveslot_lang
pub struct Recordable { pub steps: Vec<Step>, … }
pub enum NotRecordable { NoBody, NotPlpgsql, NotUnderstood { line: u32 }, EndsTransaction { line: u32 } }
pub fn recordable(text: &str) -> Result<Recordable, NotRecordable>;
impl Recordable { pub fn copy(&self, mark: &str, first_step: u32) -> String; }
```

- `P` collects a step at each statement: its start, from the `<<label>>` if it has one, and the variables in reach. `block()` knows whether it is the outermost one and adds the places for `End`. `First` is the first statement of the outermost block; for an empty body it is its `End`.
- Not understood: any `Problem::Syntax` of the reader; a statement that is no assignment and does not start with a word of the closed list `SQL_STARTS` (`select with values table insert update delete merge truncate call copy do create alter drop comment grant revoke set reset show lock analyze explain refresh reindex cluster notify listen unlisten security import`); a `create` that contains `begin atomic`; a variable whose name has a line break. `EndsTransaction` is a `commit` or `rollback` statement.
- Variables: the innermost of each name, compared as the server folds it, from the text of the declaration. Parameters without a name are `$n`, counted over all parameters, `OUT` included. `RETURNS trigger` adds `NEW`, `OLD`, `TG_OP`; `RETURNS event_trigger` adds `TG_EVENT`, `TG_TAG` and not `NEW` or `OLD`.
- The copy puts the body between `$ss_<mark>$`, whatever quotes it had, with the reports added to it, and leaves the rest of the text alone. A report is one line and ends with a space:

```
RAISE INFO '<mark> %', pg_catalog.json_build_array(7, pg_catalog.json_build_array(pg_catalog.left(pg_catalog.to_json("total")::text, 1001), …)); 
```

- [ ] **Step 1: Failing tests in `saveslot-lang`:**
  - `every_statement_is_a_step`: one body with `IF/ELSIF/ELSE`, `LOOP`, `WHILE`, both `FOR`s, `FOREACH`, both `CASE`s, a nested block, `EXCEPTION`, `EXECUTE … INTO … USING`, `RAISE … USING`, `RETURN QUERY`, cursor statements → the expected list of `(line, first word)`
  - `a_label_belongs_to_its_loop`: the report stands before `<<outer>>`
  - `the_end_is_reported_before_the_handlers`: a body with `EXCEPTION WHEN a … WHEN b …` has the `End` step at three places, all with the line of `END`
  - `each_name_is_itself` (Review Focus 2): `Total`, `"Total"`, `"we ird"`, `"user"` and an inner `total` that hides the outer one
  - `parameters_without_names_keep_their_number`: `(integer, OUT integer, INOUT text)` → `$1 $2 $3`; `(integer DEFAULT 5, app.kind, x app.kind, numeric(10,2), double precision)` → `$1 $2 x $4 $5`
  - `an_option_line_is_understood`: `#variable_conflict use_variable` before `DECLARE`; also no finding in `plpgsql_findings`
  - `a_body_in_plain_quotes_works`: `'… it''s …'` and `E'…'`
  - `more_than_ninety_variables_come_in_groups`
  - `it_refuses_what_it_does_not_understand`: `FROBNICATE x;`, a missing `END IF`, `BEGIN ATOMIC` inside, `COMMIT`, a SQL-language function, a `DO` block, each with its line
  - `without_its_reports_the_copy_is_the_original` (property test, over bodies put together from the statements above): the body comes back byte for byte, each statement keeps its line, and no report contains a line break
- [ ] **Step 2:** `cargo test -p saveslot-lang -- recording plpgsql` fails; implement; it passes, and so does the whole `saveslot-lang` suite; clippy. Changelog, under **Fixed**: "The routine editor no longer underlines a `#variable_conflict` line as an error."

### Task 2: The recording and the stepping rules

**Files:** modify `crates/saveslot-core/src/recording.rs`, `Cargo.toml` (`raw_value`); create `crates/saveslot-core/src/recording/{reports,stack,replay}.rs`

**Interfaces — consumes** `Step`. **Produces:**

```rust
pub struct RecordedRoutine { pub schema: String, pub name: String, pub text: String, pub steps: Vec<Step> }
pub struct Argument { pub schema: String, pub shown: String }                 // both as the server writes them
pub struct ServerMessage { pub severity: String, pub code: Option<String>, pub message: String, pub context: Option<String> }
pub enum Flow { Go, Stop }
pub struct Limits { pub steps: usize, pub bytes: usize }                      // Default: 10_000, 64 MiB
pub struct Recorder;
impl Recorder {
    pub fn new(mark: String, routines: Vec<RecordedRoutine>, limits: Limits) -> Self;   // steps are numbered through, in order
    pub fn set_signature(&mut self, routine: usize, arguments: Vec<Argument>);
    pub fn message(&mut self, m: ServerMessage) -> Flow;                       // after Stop, everything is dropped
    pub fn len(&self) -> usize;
    pub fn finish(self, end: RunEnd) -> Recording;
}
pub enum RunEnd { Finished(StatementOutcome), Failed(DbError), Cancelled, ConnectionLost(String) }
pub struct Recording { pub routines: Vec<RecordedRoutine>, pub calls: Vec<Call>, pub moments: Vec<Moment>, pub messages: Vec<OwnMessage>, pub end: RunEnd, pub limit: Option<Limit> }
pub struct Call { pub routine: usize, pub caller: Option<usize> }
pub struct Moment { pub call: usize, pub step: usize, pub stack: Vec<Frame>, pub values: Vec<Value> }   // innermost first
pub struct Frame { pub call: usize, pub moment: Option<usize>, pub line: Option<u32> }   // the caller's last moment: its variables
pub struct Value { pub text: Option<String>, pub cut: bool }                  // None is NULL; JSON as the server wrote it
pub struct OwnMessage { pub after: Option<usize>, pub severity: String, pub text: String }

pub struct Breakpoints;                                                        // (routine, line)
impl Breakpoints { pub fn toggle(&mut self, r: &Recording, routine: usize, line: u32) -> Option<u32>; pub fn lines(&self, routine: usize) -> Vec<u32>; }
impl Recording {
    pub fn into(&self, at: usize) -> Option<usize>;
    pub fn back(&self, at: usize) -> Option<usize>;
    pub fn over(&self, at: usize, b: &Breakpoints) -> Option<usize>;
    pub fn out(&self, at: usize, b: &Breakpoints) -> Option<usize>;
    pub fn next_breakpoint(&self, at: usize, b: &Breakpoints) -> Option<usize>;
    pub fn previous_breakpoint(&self, at: usize, b: &Breakpoints) -> Option<usize>;
    pub fn changed(&self, at: usize) -> Vec<bool>;                             // against the last moment of the same call
    pub fn error_place(&self) -> Option<(usize, u32)>;                         // routine and line, from the error's context
}
pub fn fields(value: &str) -> Option<Vec<(String, String)>>;                   // a record's fields, in order, digits untouched
```

- A message is a report only if it is `INFO`, starts with the mark and a space, and the rest reads as `[step, [..], ..]` with a known step and as many values as the step has variables. Anything else is a message of the function's own, put with the last moment, and cut after 10,000 characters.
- A context line counts as a caller if it holds the signature of a recorded routine with no quotation mark in front of it, and a number after it: that is the line. Words are never compared. Lines of routines that are not recorded are left out.
- The server counts lines from the opening quote. A line becomes one of the text through the step with that `body_line`; without one, by the distance of the routine's first step.
- `over` is the next moment whose call is in the stack at `at`; `out` the same without the innermost call. A breakpoint on the way stops both. With no such moment, both go to the last one; at the last one they are `None`. `next_breakpoint` without one goes to the last moment, `previous_breakpoint` to the first.
- A breakpoint on a line without a step moves to the next line of that routine that has one, or is not set. With two statements in the line, only the first one stops.

- [ ] **Step 1: Failing tests:**
  - `a_nested_call_has_its_caller`; `recursion_is_one_call_each`; `two_calls_in_one_line_are_two`; `a_caught_error_takes_its_calls_off_the_stack`; `a_trigger_is_called_by_the_statement` (Review Focus 3), each from messages copied from a real server
  - `a_routine_that_is_setting_up_its_variables_is_the_caller`: the caller's frame has no moment, and its first step later joins the same call
  - `signatures_match_with_and_without_schemas`: `f(app.kind, integer)`, `app.f(kind, integer)`; two schemas with the same routine, one on the stack; `"we ird"."F"(integer)`
  - `translated_messages_work`: the German, French and Japanese form of the context line
  - `sql_text_in_the_context_is_not_a_caller`: `SQL statement "select 'f(integer) 3'"`
  - `a_message_that_only_looks_like_a_report_is_the_functions_own`: wrong mark, unknown step, too few values
  - `null_a_json_null_and_an_empty_text_are_three_things`; `a_long_value_is_cut_and_says_so` (1,000 stays, 1,001 is cut, with `é` at the edge)
  - `fields_keep_every_digit`: `12345678901234567890.123`, two fields with one name, a nested record; a record that was cut gives `None`
  - `the_limits_stop_it`: step 10,001 and the byte limit → `Stop`, `limit` is set, and the 10,000 stay
  - `back_undoes_into`, `over_never_ends_deeper`, `out_ends_in_a_caller_or_at_the_end`, `every_step_moves_forward_or_is_off` (property tests over random call trees and breakpoints)
  - `a_breakpoint_moves_to_the_next_statement`; `one_line_stops_once`; `only_changes_in_the_same_call_are_marked`
- [ ] **Step 2:** `cargo test -p saveslot-core recording` fails; implement; passes; clippy.

### Task 3: Which routines are reached

**Files:** modify `crates/saveslot-lang/src/recording.rs`; create `crates/saveslot-pg/src/queries/pg/recordable.sql`, `crates/saveslot-pg/src/record.rs`, `crates/saveslot-pg/tests/record.rs`

**Interfaces — produces:**

```rust
// saveslot_lang
pub fn reached(text: &str) -> (BTreeSet<(Option<String>, String)>, BTreeSet<(Option<String>, String)>);   // routines, tables; empty if there is no PL/pgSQL body
// saveslot_pg::record
pub struct ServerRoutine { pub oid: u32, pub schema: String, pub name: String, pub arguments: Vec<Argument>, pub kind: ObjectKind, pub definition: String, pub may_replace: Result<(), MayNot> }
pub enum MayNot { NotOwner(String), NoCreate(String) }          // the owner; the schema
pub type Names = BTreeSet<(Option<String>, String)>;            // schema if written, name
pub struct Found { pub root: Option<ServerRoutine>, pub others: Vec<ServerRoutine>, pub more: bool, pub values_are_logged: bool }
/// `read` gives the routines and tables a text reaches.
pub async fn find_routines(session: &SessionHandle, root: Option<u32>, text: &str, read: &(dyn Fn(&str) -> (Names, Names) + Send + Sync)) -> Result<Found, CoreError>;
```

- `reached`: names directly followed by `(` that are no words of SQL, and tables after `insert into`, `update [only]`, `delete from [only]`, `merge into`, `truncate [table] [only]`, `copy`. Names are folded as the server does.
- **`saveslot-pg` does not depend on `saveslot-lang`,** and that stays so: the app passes `saveslot_lang::reached` as `read`, and calls `recordable` on each definition that comes back.
- One query a round: PL/pgSQL routines whose name was reached (with that schema, or any if none was written), and the functions of enabled triggers on the tables reached. It leaves out `pg_catalog` and `information_schema`, and uses `pg_has_role(proowner, 'USAGE')` and `has_schema_privilege(…, 'CREATE')`. Names travel as bound values. Rounds go on until nothing is new or 50 are found; then `more` is set.
- `values_are_logged`: `log_min_messages` contains `debug` or `info`, which also fits the list form of newer servers.

- [ ] **Step 1: Failing tests:** in `saveslot-lang`, `reached_names`: `app.f(1)`, `"F"(1)`, `coalesce(`, `f` without a parenthesis, `INSERT INTO app.t`, `UPDATE ONLY t`, a name in a string or a comment. In `tests/record.rs`: `it_finds_what_a_routine_reaches` (root → `a` → `b`, a trigger function of a table it writes to, and none of a table it only reads); `a_circle_ends`; `a_disabled_trigger_is_not_found`; `a_routine_of_someone_else_says_whose_it_is` and `without_create_on_the_schema_it_says_so`, both as a plain role; `fifty_is_the_most`; `overloads_all_come`.
- [ ] **Step 2:** `cargo test -p saveslot-lang recording` and `cargo test -p saveslot-pg --test record` fail; implement; pass; clippy and `check-deps.sh`.

### Task 4: The run

**Files:** modify `crates/saveslot-pg/src/record.rs`, `session.rs` (`raw_connect` and `spawn_connection` take what to do with a message, instead of the queue), `exec.rs`

**Interfaces — consumes** Tasks 1–3. **Produces:**

```rust
pub struct CopyToRun { pub routine: RecordedRoutine, pub sql: String }
pub struct RecordRequest { pub mark: String, pub copies: Vec<CopyToRun>, pub statement: String, pub binds: Binds, pub limits: Limits }
pub fn check_statement(sql: &str) -> Result<(), NotRun>;         // NotRun::{Empty, MoreThanOne, EndsTransaction, NotInTransaction}
pub fn record(rt: &DriverRuntime, profile: &ConnectionProfile, password: Option<Secret>, request: RecordRequest) -> RecordRun;
impl RecordRun { pub fn steps(&self) -> usize; pub fn cancel(&self); pub async fn finished(self) -> Result<Recording, RecordError>; }   // dropping it cancels
pub enum RecordError { Connect(CoreError), ReadOnly, OldStrings, Statement(NotRun), Refused { routine: String, error: DbError } }
```

In this order, on a new connection that is set up as a console's is:

1. `BEGIN`. `SHOW transaction_read_only` must be `off` and `standard_conforming_strings` `on`, or it ends with `ReadOnly` or `OldStrings`. `SET LOCAL max_parallel_workers_per_gather = 0`.
2. Each copy through the extended protocol. After each one its arguments are read from the `pg_proc` row whose `prosrc` holds the mark and which was not there before, for `set_signature`.
3. The statement, with the text casts of `run_bound`. Its first `prepare` may fail to find the types and would then end the transaction, so it stands between `SAVEPOINT` and `ROLLBACK TO SAVEPOINT`. Messages count from here on.
4. `ROLLBACK`, whatever happened, then the connection is closed. If `ROLLBACK` cannot be sent, the connection is dropped.

- The recorder runs where the messages arrive, so a limit takes effect at once and memory stays bounded. `Stop` and `cancel()` send a cancel, again every 400 ms until the statement ends. After 10 seconds the connection is dropped.
- A 57014 that nobody asked for (the profile's statement timeout) is `Failed`, not `Cancelled`.
- `check_statement` lets through what `classify_statement` calls `Read`, `Write` or `Ddl`. `PREPARE`, `VACUUM`, `SET` and the like are `NotInTransaction`.

- [ ] **Step 1: Failing tests** (`tests/record.rs`; each compares `pg_get_functiondef`, the rows and `pg_stat_activity` before and after):
  - `nothing_of_a_run_stays`: after success, an error, a cancel, each limit, and `pg_terminate_backend` in the middle; also that another session calls the original during the run
  - `no_statement_can_keep_the_copies` (Review Focus 1): the five cases named there
  - `the_recorded_function_returns_what_the_original_returns`: for the functions of the seeded schema that take no table, and all below
  - `values_are_right`: the names of Review Focus 2; a record, one without a row, `NEW`/`OLD` for insert, update and delete, `json` with `\u0000`, `numeric` with 40 digits, `Infinity`, `NULL`, 101 variables
  - `calls_are_right`: Review Focus 3 on the server, and two calls from one line, `EXECUTE`, a call in a variable's first value, a function with its own `search_path`
  - `found_and_row_count_survive`; `an_immutable_function_is_recorded_once`; `a_strict_function_with_null_has_no_steps`
  - `a_procedure_that_commits_inside_a_call_fails_with_its_reason`; `the_error_is_at_its_line`
  - `cancel_ends_a_function_that_catches_everything` (Review Focus 4), within 15 seconds
  - `dropping_the_run_leaves_no_session` (Review Focus 5)
  - `a_refused_copy_names_the_routine`, and the statement did not run; `a_read_only_profile_does_not_connect`; `a_server_that_is_read_only_is_refused`
  - `the_statement_timeout_is_an_error`; `types_are_found_for_plain_parameters`: `SELECT f(:x)` without a cast
- [ ] **Step 2:** `cargo test -p saveslot-pg --test record` fails; implement; passes three times on PostgreSQL 18, and once on 15 (both images are on this computer).
- [ ] **Step 3:** The whole `saveslot-pg` suite passes, since `raw_connect` changed; clippy. No output of the tests or of `tracing` contains a value of a variable.

### Task 5: The start dialog

**Files:** create `crates/saveslot-app/src/record_dialog.rs`, `record_ui_tests.rs`; modify `routine_tab.rs`, `main_window.rs`, `actions.rs`, `keymap/catalogue.rs`, `locales/en-US.ftl`

**Interfaces — consumes** Tasks 1, 3, 4. **Produces:**

- Action `RecordRun` ("Record run…"), and the button beside **Run**. It is there for a function, procedure or trigger function in PL/pgSQL where the capabilities allow it; from a trigger's own tab one opens its function, as today. It is off, with the reason as its tooltip: "This connection is read-only.", "Your guard rules do not allow schema changes here.", or why the text cannot be recorded, with its line.
- `RoutineTabEvent::Record(RecordStart)`, `struct RecordStart { database, root: Option<u32>, name, text, call: Option<String> }`; `record_dialog::open(start, last: Option<Filled>, conns, window, cx)`, which emits `RecordEvent::Start(RecordRequest, Filled)`. `Filled` holds the statement, the values and what is not ticked, in memory only.
- The mock-up the owner approved gives the layout. The statement is an editor; its parameters are found again at each change with `find_params`, and keep the values typed so far. Parameters use the notations set for the connection's SQL; `${name}` is refused: "Write the value into the statement instead."
- The list of routines loads in the background; **Record** waits for it. The dialog makes one copy of each ticked routine, with a new random mark for each run (a `uuid` without its dashes); the editor's text goes through `routine::compile` first, so it is one definition with `CREATE OR REPLACE`. A line that cannot be ticked says why: "Belongs to billing_owner", "You may not create in schema app", "Line 12 is not understood".
- On production: "This is a production connection. The run is undone, but it holds its locks until it ends." with a box to tick. The same box where the guard rules ask.
- Always: "Everything the run does in the database is undone. Sequence numbers it uses stay used, and so does anything done outside the database." With `values_are_logged`: "This server writes the values to its log."

- [ ] **Step 1: Failing UI tests:** `it_asks_for_the_parameters`; `changing_the_statement_changes_the_fields_and_keeps_values`; `it_lists_what_the_routine_reaches`, with the reason of one that cannot be recorded; `text_that_is_not_compiled_is_recorded`, and the server still has the old text; `a_trigger_function_starts_empty`; `a_transaction_command_is_refused_at_once`; `production_always_asks`; `a_guard_rule_that_refuses_turns_it_off`; `read_only_turns_it_off`; `there_is_no_button_elsewhere` (CockroachDB, SQLite, a SQL-language function); `it_works_with_the_keyboard`.
- [ ] **Step 2:** `cargo test -p saveslot-app -- record_ui` fails; implement; passes three times; clippy.

### Task 6: The recording tab

**Files:** create `crates/saveslot-app/src/recording_tab.rs`, `recording_tab/panels.rs`; modify `main_window.rs` (`TabView::Recording`), `actions.rs`, `keymap.rs`, `keymap/catalogue.rs`, `keymap/presets/saveslot.toml`, `crates/saveslot-core/src/keymap.rs` (`Area::Recording`), `record_ui_tests.rs`, `locales/en-US.ftl`

**Interfaces — consumes** Tasks 2, 4, 5. **Produces** `RecordingTab::new(name, run: RecordRun, filled, conns, cx)`, title "{ $name } (recording)".

| Action | Key | Button |
|---|---|---|
| `StepBack` | `shift-f7` | Back |
| `StepOver` | `f8` | Over |
| `StepInto` | `f7` | Into |
| `StepOut` | `shift-f8` | Out |
| `NextBreakpoint` / `PreviousBreakpoint` | `f9` / `shift-f9` | Next breakpoint / Previous breakpoint |
| `ToggleBreakpoint` | `secondary-f8` | a click in the margin |
| `RecordAgain` | none | Record again |

The keys are the same in all three presets, and work in the area Recording only, which lies in the main window. The keymap page lists the area as "Recording".

- While it runs: "Recording… { $count } steps" and **Cancel**. The count is read every 200 ms. Then it stands on the first step.
- The source is a read-only editor. A `LineDecorationProvider` marks the current line and draws the breakpoints; the line is also named in the text above ("Step 7 of 31, line 12 of app.order_total"), so colour is not the only sign.
- A click on a frame shows that caller's line and variables without moving; the next step returns to the current call. A frame without a moment says "Setting up its variables".
- **Variables:** name and value; a record opens to its fields; `NULL` as in the grid; "cut after 1,000 characters"; a dot and the words "changed" for a screen reader.
- **Messages** lists the function's own, and a click goes to their step. **Result** is a table with the console's `ResultSetDelegate`, read-only, or the row count.
- Ends, above the source: the error with its SQLSTATE at its line; "The run ended without entering the function."; "Stopped after 10,000 steps."; "Stopped after 64 MB of values."; "You cancelled the run. These are the steps up to there."; "The connection was lost. The server undoes the run by itself."; for `invalid transaction termination` (2D000): "The function called a procedure that ends the transaction. That cannot be recorded."
- Closing the tab, disconnecting and quitting drop the `RecordRun`, without a question. A history entry has the statement with its placeholders and "-- recorded, then undone" above it.

- [ ] **Step 1: Failing UI tests:** `it_steps_into_over_and_out`; `back_goes_back`; `buttons_are_off_at_the_ends`; `a_breakpoint_stops_the_replay` (the phase's acceptance), set with the key and in the margin; `into_shows_the_other_routine`; `a_caller_shows_its_variables`; `a_change_is_marked`; `a_record_opens`; `an_error_is_at_its_line`; `nothing_reached_says_so`; `a_limit_says_so`; `cancel_keeps_the_steps`; `record_again_is_filled_in_and_asks_on_production`; `closing_the_tab_ends_the_run` (Review Focus 5); `history_has_no_values`; `keys_do_not_clash` (the existing keymap tests with the new area).
- [ ] **Step 2:** `cargo test -p saveslot-app -- record_ui keymap` fails; implement; passes three times; clippy. Changelog, under **Added**: "**Record a PL/pgSQL run (PostgreSQL):** run a function once, then step through it forwards and backwards with breakpoints, variables and the call stack. Nothing to install on the server, and everything the run did is undone."

### Task 7: Documents and the whole check

- [ ] ADR-106 (record instead of `pldbgapi`; the copy and its rollback; the extended protocol as the guard; signatures and first steps instead of words; what is not recorded). Next free number in `CLAUDE.md`: 107. Spike S25: closed as not needed. ADR-085's debugger section points to ADR-106.
- [ ] `docs/user/routines.md`, "Record a run": the steps, the keys, what is not undone, what is not found (`EXECUTE`, operators, defaults, views), that loops are one step and then their statements, that deferred checks do not run. `CONTEXT.md`: *recording*, *step*, *recorded copy*. Phase 17l: goal, work, tests and acceptance as the design has them, with the plan linked; tick nothing. `docs/roadmap.md`: DBG-1 and the lines about the debugger; `phase-21-carry-over-and-release.md`. In the design: the report as built. `CHANGELOG.md`, with `### Internal`.
- [ ] `.github/workflows/weekly.yml`: `--test record` joins the PostgreSQL matrix (15 to 18), with 14 added for it, the oldest version SaveSlot supports.
- [ ] Start the test servers (`docker compose -f dev/docker-compose.yml --profile secure --profile seeded up -d --wait`) and set the ten variables of CLAUDE.md. `cargo fmt --all`; `cargo clippy --workspace --all-targets -- -D warnings`; `cargo test --workspace`, built once and then run in parts side by side where they do not share a server; `record` and `record_ui` three times; `./scripts/check-deps.sh`. Then stop the servers.
- [ ] **Look at it** in a real window with `SAVESLOT_CONFIG_DIR` set to a temporary folder and the seeded database: record a function with a nested call and a trigger, step with buttons and keys, a breakpoint in the margin, an error, an endless loop that is cancelled; on a light, a dark and a high-contrast theme and in a small window. Name in the report what was not looked at.
