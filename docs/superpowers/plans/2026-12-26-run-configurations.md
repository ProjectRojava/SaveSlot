# Run Configurations Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Named run configurations, kept on this computer or in the workspace, that run a file or console with one click exactly as by hand.

**Architecture:** `saveslot-core::run_config` (pure) holds the model, the TOML form and the rules for shared configurations. `saveslot-store` keeps the two `run.toml` files. In `saveslot-app`, `RunConfigs` lists them and says why one cannot run; the main window opens the target, and `QueryTab` applies the settings and goes through its existing run path.

**Tech Stack:** Rust 2024, GPUI Kit `=0.12.0`, `toml_edit`, `proptest`. No new dependency.

**Spec:** `docs/superpowers/specs/2026-12-26-run-configurations-design.md`. It holds the screens, the order of a run and the safety rules; this plan does not repeat them.

## Decided while planning

The code showed five things the spec does not say. Each keeps its intent.

- **An empty console loses its number when SaveSlot quits,** without being closed. So on connecting, every console configuration of that connection whose number has no kept draft loses its console too.
- **A console saved as a file** gives up its number and becomes that file. Its configurations follow it to the file.
- **A personal configuration says which list its data source is in:** `source` for one of the workspace, `connection` for one of this computer. Ids in a committed file can be copied, so one key for both could be taken over by a workspace.
- **One list of secret names.** The parameter dialog does not know `private_key`, the workspace check does not know `credential`. They become one function, so the dialog masks `private_key` as well.
- **The command that opens the menu opens the search box instead,** listing only configurations. The kit cannot open a button's menu from a command. The title bar button opens the menu as drawn.

## Global Constraints

- `.saveslot/run.toml`: `format = 1`. Config folder `run.toml`: `version = 1`, `needs = "0.10.0"`. Entries are `[[configuration]]`; keys `id`, `name`, `file`, `console`, `source`, `connection`, `workspace`, `database`, `schema`, `transactions` (`auto`, `manual`, `smart`; absent = as the connection), `stop-on-error`, `[configuration.values]` (text, or `{ null = true }`).
- Nothing from either file may panic; no `unwrap`/`expect` on it. What cannot be read is left out, named, and kept in the file.
- A secret value never reaches a file, a log, an error text or a test's output.
- Every run goes through `QueryTab::begin_run`. No new path sends SQL, and no guard rail, confirmation or read-only check is skipped.
- Nothing runs because a folder opened, a file changed or a connection was made.
- Files are read in event handlers, never in `render`. The UI branches on `Capabilities`, never on `EngineKind`.
- `saveslot-core` has no I/O and knows no GPUI (`scripts/check-deps.sh`).
- New UI strings live in `crates/saveslot-app/locales/en-US.ftl`, sentence case, plain language.
- Every task adds its line to `CHANGELOG.md` under `## [Unreleased]` in the same commit. Work users cannot reach yet goes under `### Internal`.
- Commits go to the local `v0.10` branch, without a worktree. Stage by path; look at `git log` and `git status` before each commit. Pushing needs the owner's word.
- Before each commit: `cargo fmt --all` and `cargo clippy --workspace --all-targets -- -D warnings`.

## Review Focus

1. The script changed on disk (a pull) while its tab is open and unchanged: the new text runs, not the old one (Task 5).
2. **Run** pressed twice quickly, or while the file is still opening: it runs once (Task 5).
3. The file has grown past 8 MiB: nothing runs, and the message names **Run SQL script…** (Task 5).
4. After a run, the user picks another schema or changes the file's data source: the configuration's schema does not come back (Task 4).
5. Two entries with the same id or name after a merge: the second is left out or named, never run in place of the first (Task 1).

## Files

| File | Holds |
|---|---|
| `crates/saveslot-core/src/run_config.rs`, `run_config/{file,tests}.rs` | model and rules; the TOML form |
| `crates/saveslot-store/src/run_configs.rs` | reading and changing both files |
| `crates/saveslot-app/src/run_configs.rs` | the list, what is wrong with each, the last used, moves |
| `crates/saveslot-app/src/query_tab/configured.rs` | applying a configuration to a tab and running it |
| `crates/saveslot-app/src/main_window/run_config.rs` | the order of a run, the switch, the title bar button |
| `crates/saveslot-app/src/run_config_dialog.rs` | create, edit, duplicate, delete |
| `crates/saveslot-app/src/run_config_ui_tests.rs` | UI tests |

---

### Task 1: The model and its file form

**Files:**
- Create: `crates/saveslot-core/src/run_config.rs`, `run_config/file.rs`, `run_config/tests.rs`
- Modify: `crates/saveslot-core/src/lib.rs`, `workspace.rs`, `workspace/secrets.rs`; `crates/saveslot-lang/src/params.rs` (re-export the core function), `CHANGELOG.md`

**Interfaces:**
- Produces:

```rust
pub enum Place { Workspace, Computer }
pub enum Script { Inside(RelPath), File(PathBuf), Console(i64), Gone }
pub enum SourceRef { Workspace(Uuid), Computer(Uuid) }
pub struct RunConfig {
    pub id: Uuid,
    pub name: String,
    pub script: Script,
    pub source: SourceRef,
    /// The workspace a personal one belongs to; `None` in a workspace's own file.
    pub workspace: Option<Uuid>,
    pub database: Option<String>,
    pub schema: Option<String>,
    pub transactions: Option<TxMode>,
    pub stop_on_error: bool,
    /// `None` is NULL. A name that is missing is asked for.
    pub values: BTreeMap<String, Option<String>>,
}
impl RunConfig {
    pub fn check(&self, place: Place, others: &[RunConfig]) -> Result<(), Unfit>;
}
/// The mode a run gets, and whether a shared configuration's was made safer.
pub fn run_mode(chosen: Option<TxMode>, place: Place, production: bool) -> (TxMode, bool);

pub struct RunConfigDoc { /* DocumentMut, Place */ }
impl RunConfigDoc {
    pub fn new(place: Place) -> Self;
    pub fn parse(text: &str, place: Place) -> Result<Self, FormatError>;
    pub fn is_newer(&self) -> bool;
    /// In file order, and what was left out and why.
    pub fn configs(&self) -> (Vec<RunConfig>, Vec<String>);
    pub fn set(&mut self, config: &RunConfig);
    pub fn remove(&mut self, id: Uuid);
    pub fn to_text(&self) -> String;
}
// saveslot_core::workspace
pub fn is_secret_name(name: &str) -> bool;
```

- `Unfit` is an enum with a message each: `NoName`, `NameTaken`, `ScriptOutside`, `ConsoleShared`, `SourceNotShared`, `SecretValue(String)` (holds the parameter's name).

- [ ] **Step 1: Write the failing tests** in `run_config/tests.rs`:
  - `the_file_from_the_design_reads_back`: the TOML of the spec gives `smart`, `stop_on_error == true`, `values["month"] == Some("2026-12")`, `values["region"] == None`.
  - Property `every_configuration_survives_a_round_trip`, with parameter names like `?1`, `$2`, `a.b`, `"`, and names and values in any script.
  - `a_change_keeps_comments_unknown_keys_and_other_entries`: byte-equal outside the changed entry.
  - Property `a_secret_name_or_its_value_never_reaches_the_text`: for every name with `is_secret_name`, `set` writes neither.
  - `a_secret_value_somebody_wrote_by_hand_is_not_used`: read, the name is missing from `values`, so it is asked for.
  - `an_empty_value_means_ask`: `month = ""` reads as missing, and `set` never writes one.
  - `a_shared_entry_that_leaves_the_folder_is_left_out`: `file = "../x.sql"`, `/x.sql`, `C:\x.sql`; also `connection`, `console` and `workspace` in a shared file. Each gives one note naming the entry.
  - `an_unknown_transaction_mode_is_not_guessed`: `transactions = "fast"` leaves the entry out with a note.
  - `a_second_entry_with_the_same_id_is_left_out`; `a_second_entry_with_the_same_name_is_read_and_noted`.
  - `what_a_shared_one_may_not_hold`: one assertion per `Unfit` variant.
  - `auto_commit_becomes_smart_only_for_a_shared_one_on_production`: `run_mode(Some(Auto), Workspace, true) == (Smart, true)`; `(Some(Auto), Computer, true) == (Auto, false)`; `(None, Workspace, true) == (Smart, false)`; `(None, _, false) == (Auto, false)`; `(Some(Manual), Workspace, true) == (Manual, false)`.
  - In `workspace/secrets.rs`: `both_checks_know_the_same_names`: `passwd`, `api_key`, `credential`, `private_key`, `DB_Password` are secret, `user_id` is not.
- [ ] **Step 2:** Run `cargo test -p saveslot-core run_config`. Expected: does not compile.
- [ ] **Step 3: Implement.** Follow `WorkspaceDoc::set_source` for changing one entry in place. `is_secret_name` is the union of the two lists and replaces `SECRET_KEYS` in `walk_table`; `saveslot_lang::is_secret_name` becomes a re-export.
- [ ] **Step 4:** Run `cargo test -p saveslot-core -p saveslot-lang -p saveslot-schema`. Expected: PASS.
- [ ] **Step 5: Commit** `Describe run configurations`, with the spec and this plan. Changelog, *Internal*: the model, and the plan's documents. *Changed*: a parameter named like a private key is hidden while you type and never remembered.

### Task 2: The two files

**Files:**
- Create: `crates/saveslot-store/src/run_configs.rs`
- Modify: `crates/saveslot-store/src/lib.rs`, `newer.rs`, `docs/decisions/ADR-096-files-from-a-newer-saveslot.md` (one line), `CHANGELOG.md`

**Interfaces:**
- Consumes: `RunConfigDoc`, `Place`, `check_secrets`, `atomic_write`, `OpenWorkspace::{read, write}`.
- Produces:

```rust
#[derive(Debug, Default)]
pub struct LoadedRunConfigs { pub configs: Vec<RunConfig>, pub notes: Vec<String> }
impl Store {
    pub fn load_run_configs(&self) -> LoadedRunConfigs;
    pub fn change_run_configs(&self, change: impl FnOnce(&mut RunConfigDoc)) -> Result<(), StoreError>;
}
impl OpenWorkspace {
    pub fn load_run_configs(&self) -> LoadedRunConfigs;
    pub fn change_run_configs(&self, change: impl FnOnce(&mut RunConfigDoc)) -> Result<(), WorkspaceError>;
}
```

- [ ] **Step 1: Write the failing tests:**
  - `a_change_is_made_on_the_file_as_it_is_now`: load, edit the file by hand, change another entry; both changes are there.
  - `no_file_is_no_configurations_and_nothing_is_written_by_reading`: no `.saveslot/` appears.
  - `a_damaged_file_is_reported_and_left_as_it_is`, for both places: loading gives a note, changing gives an error, the bytes stay.
  - `a_file_over_one_mebibyte_is_not_overwritten`: in a workspace, `read` gives `None` for it as for a missing file. Changing must tell them apart and return `Unreadable`.
  - `a_newer_file_is_named_before_start_and_never_written`: `newer_files()` lists the personal `run.toml`; a workspace's newer one gives `WorkspaceError::Newer`.
  - `a_url_with_a_password_is_refused_and_names_the_parameter`, for both places; the error holds the parameter's name and not the value.
- [ ] **Step 2:** Run `cargo test -p saveslot-store run_config`. Expected: does not compile.
- [ ] **Step 3: Implement.** The personal file runs `check_secrets` before writing, too. Add its `FORMAT` to `newer_files`.
- [ ] **Step 4:** Run `cargo test -p saveslot-store`. Expected: PASS.
- [ ] **Step 5: Commit** `Keep run configurations in run.toml`. Changelog, *Internal*.

### Task 3: The list, and what is wrong with each

**Files:**
- Create: `crates/saveslot-app/src/run_configs.rs`, `run_config_ui_tests.rs`
- Modify: `crates/saveslot-app/src/main.rs`, `main_window.rs` (`files_moved`/`move_mappings`, `became_file`, `restore_consoles`, `close_tab`), `workspace_state.rs`, `locales/en-US.ftl`, `CHANGELOG.md`

**Interfaces:**
- Consumes: Task 2; `LocalDb::{kv_get, kv_set}`; `query_tab::leads_out`.
- Produces:

```rust
pub struct Listed {
    pub config: RunConfig,
    pub place: Place,
    /// The connection as the app knows it, when there is one.
    pub profile: Option<ConnectionProfile>,
    /// Where the script is, for a file.
    pub path: Option<PathBuf>,
    pub problem: Option<String>,
}
pub struct RunConfigs { /* listed, last, notes */ }
impl RunConfigs {
    pub fn new(cx: &mut Context<Self>) -> Self;          // reads once
    pub fn refresh(&mut self, cx: &mut Context<Self>);   // reads both files again
    pub fn listed(&self) -> &[Listed];
    pub fn last(&self) -> Option<&Listed>;
    pub fn set_last(&mut self, place: Place, id: Uuid, cx: &mut Context<Self>);
    /// `Err(Changed)` when the entry is not `before` any more; nothing is written then.
    pub fn save(&mut self, before: Option<(Place, RunConfig)>, now: (Place, RunConfig), cx: &mut Context<Self>) -> Result<(), SaveError>;
    pub fn delete(&mut self, place: Place, id: Uuid, cx: &mut Context<Self>) -> Result<(), String>;
    pub fn script_moved(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) -> Result<(), String>;
    pub fn console_became_file(&mut self, profile: Uuid, slot: i64, path: &Path, cx: &mut Context<Self>);
    /// Consoles of `profile` that are not in `kept` are gone.
    pub fn consoles_left(&mut self, profile: Uuid, kept: &[i64], cx: &mut Context<Self>);
}
// WorkspaceState
pub fn tagged_production(&self, profile: Uuid) -> bool; // by the file or by the user
```

- `MainWindow` gets `pub run_configs: Entity<RunConfigs>`, made in `new`; it refreshes when the open workspace changes.
- The last used is kept in `saveslot.db` under `run-configuration:<workspace id, or none>`.

- [ ] **Step 1: Write the failing tests** (use `files_app`, `project`, and `add_source` from `mapping_ui_tests.rs`, made `pub(crate)`):
  - `each_problem_is_named`: file missing: "{file} is not there any more."; data source missing: "Its data source is not there any more."; console gone: "Its console was closed."; a link out of the folder: "{file} is outside the workspace."; a DDL folder: "{source} is a folder of DDL files, so nothing can run on it."
  - `a_personal_one_of_a_workspace_is_listed_only_while_it_is_open`.
  - `a_workspace_cannot_take_over_a_connection_of_this_computer`: a committed data source with the same id as a user's connection is not used for a `connection` entry.
  - `renaming_a_file_or_its_folder_takes_its_configurations_along`, shared and personal. A shared one whose file left the workspace keeps its old path and is broken.
  - `closing_a_console_takes_it_out_of_its_configurations`.
  - `a_console_number_used_again_never_belongs_to_an_old_configuration`: a configuration for an empty console, restart, new console with the same number: still "Its console was closed."
  - `a_console_saved_as_a_file_takes_its_configurations_along`.
  - `moving_to_the_other_place_writes_the_new_one_first`: with the second file not writable, the configuration is still in the first.
  - `saving_over_a_changed_or_deleted_one_is_not_done_unasked`: `Err(Changed)`, file untouched.
  - `the_last_used_is_kept_per_workspace_and_over_a_restart`.
- [ ] **Step 2:** Run `cargo test -p saveslot-app run_config`. Expected: does not compile.
- [ ] **Step 3: Implement.** `restore_consoles` calls `consoles_left` also when there are no drafts, before its early return. `WorkspaceState`'s entry keeps the tag of the file beside the user's.
- [ ] **Step 4:** Run `cargo test -p saveslot-app run_config` three times, and `mapping` and `files` once. Expected: PASS.
- [ ] **Step 5: Commit** `List run configurations and what is wrong with them`. Changelog, *Internal*.

### Task 4: A tab runs with a configuration's settings

**Files:**
- Create: `crates/saveslot-app/src/query_tab/configured.rs`
- Modify: `crates/saveslot-app/src/query_tab.rs`, `query_tab/{file,params,schema}.rs`, `locales/en-US.ftl`, `run_config_ui_tests.rs`, `CHANGELOG.md`

**Interfaces:**
- Consumes: `RunConfig`, `Place`, `run_mode`, `WorkspaceState::tagged_production`.
- Produces: `QueryTab::run_configured(&mut self, config: &RunConfig, place: Place, window, cx)`; `QueryTab::as_configuration(&self, cx) -> RunConfig` (what **Save this tab as a configuration…** starts from; values used last, without secrets).

- [ ] **Step 1: Write the failing tests:**
  - `a_run_is_the_same_as_by_hand`: on a real SQLite file, the statements sent, output, results and history entry equal those of a second tab set by hand.
  - `the_settings_are_shown_on_the_tab_and_stay`: database, schema, mode and stop on error after the run.
  - `the_configurations_schema_wins_over_the_files`: a file mapped to schema `a`, a configuration with `b`: only `SET search_path TO "b"` is sent.
  - `the_configurations_schema_ends_with_a_change_by_hand`: after `set_schema`, or a new mapping, the next run uses that one.
  - `without_a_schema_the_files_own_applies`.
  - `with_every_value_there_is_no_question`; `a_missing_value_asks_with_the_others_filled_in`: the configuration's value comes before the one used last.
  - `a_secret_is_asked_for_every_time`.
  - `a_shared_text_value_is_always_shown`: `${table}` from `Place::Workspace` opens the dialog although it has a value; from `Place::Computer` it does not.
  - `values_typed_for_a_run_are_not_written_to_the_file`.
  - `an_open_transaction_or_a_running_statement_refuses_and_changes_nothing`: mode, schema and database are as before.
  - `a_file_for_another_data_source_refuses_and_changes_nothing`.
  - `a_shared_auto_commit_is_smart_on_production_and_says_so`, with the tag from the file and with the user's own. Output: "This connection is tagged production, so this shared configuration runs in Smart mode, not Auto-commit."
  - `production_still_confirms` and `a_read_only_connection_still_refuses`, both with the cases of `guard_ui_tests.rs`.
- [ ] **Step 2:** Run `cargo test -p saveslot-app run_config`. Expected: does not compile.
- [ ] **Step 3: Implement.** Refuse first, then set anything. A field `schema_override: Option<String>` is what `mapped_schema` answers with first; `set_schema` and a changed mapping clear it. `begin_run` takes the given values from a field set by `run_configured` and cleared by every run. When nothing has to be asked it calls `confirm_params` without the dialog, so remembering, binding and the guard rails are the same code.
- [ ] **Step 4:** Run `cargo test -p saveslot-app run_config` three times, then `param`, `mapping`, `guard` and `tx_ui`. Expected: PASS.
- [ ] **Step 5: Commit** `Run a tab with a configuration's settings`. Changelog, *Internal*.

### Task 5: From a configuration to its run

**Files:**
- Create: `crates/saveslot-app/src/main_window/run_config.rs`
- Modify: `crates/saveslot-app/src/main_window.rs` (`open_file_caret`, `disconnect_to`, `do_disconnect`, `MainWindowEvent::SwitchTo`), `query_tab/file.rs` (`check_disk`), `app_view.rs` (`reopen`), `locales/en-US.ftl`, `run_config_ui_tests.rs`, `CHANGELOG.md`

**Interfaces:**
- Consumes: Tasks 3 and 4.
- Produces:

```rust
impl MainWindow { pub fn run_configuration(&mut self, chosen: &Listed, window: &mut Window, cx: &mut Context<Self>); }
/// What to show once the other data source is connected.
pub enum After { File(PathBuf), Configuration(Place, Uuid) }
// MainWindowEvent::SwitchTo { profile: Uuid, after: After }
```

- [ ] **Step 1: Write the failing tests:**
  - `running_opens_the_file_and_runs_all_of_it`; `an_open_tab_runs_its_unsaved_text`; `a_console_runs_in_its_own_tab`.
  - `a_file_changed_on_disk_runs_as_it_is_now` (Review Focus 1).
  - `pressing_run_twice_runs_once` (2): the second press while the file opens does nothing.
  - `a_file_too_large_for_the_editor_names_the_other_way` (3), saying "{file} is larger than 8 MiB. Use Run SQL script… for it."
  - `one_that_changed_since_the_menu_opened_does_not_run`: notice "{name} was changed. Look at it and run it again."; the next press runs the new one.
  - `a_broken_one_says_why_and_offers_to_edit`.
  - `the_wrong_connection_runs_nothing_before_and_after_the_switch`: title "{name} runs on {source}", text "You are connected to {current}. Nothing has run.", buttons **Cancel** and **Switch to {source}**. After the switch the file is open, the configuration is the last used, and no statement was sent.
  - `switching_still_asks_about_unsaved_work`; `another_connection_forgets_what_was_waiting`.
- [ ] **Step 2:** Run `cargo test -p saveslot-app run_config`. Expected: does not compile.
- [ ] **Step 3: Implement** in the order of the spec's "What a run does". `check_disk` and `open_file_caret` take what to do next, called after the text on disk was compared, and not at all when the file could not be opened. One `running_configuration: Option<Uuid>` in `MainWindow` is what a second press finds; it is cleared on every way out.
- [ ] **Step 4:** Run `cargo test -p saveslot-app run_config` three times, then `mapping`, `files` and `workspace`. Expected: PASS.
- [ ] **Step 5: Commit** `Run a configuration from the main window`. Changelog, *Internal*.

### Task 6: The title bar, search and commands

**Files:**
- Modify: `crates/saveslot-app/src/main_window/run_config.rs`, `main_window.rs` (`title_bar_content`, `choose_target`, `open_search`), `palette.rs`, `actions.rs`, `keymap/catalogue.rs`, `locales/en-US.ftl`, `run_config_ui_tests.rs`, `keymap_ui_tests.rs` (its counts), `docs/user/customization.md` if its table test asks for it, `CHANGELOG.md`

**Interfaces:**
- Consumes: `run_configuration`, `RunConfigs`, `Button`, `dropdown_menu` and `on_open_change` of the vendored kit.
- Produces: actions `RunLastConfiguration` ("Run the last configuration") and `ChooseRunConfiguration` ("Choose a run configuration"); in Task 7 `SaveAsRunConfiguration` ("Save this tab as a configuration") and `EditRunConfigurations` ("Edit configurations"); all in `Area::MainWindow`, without keys; `palette::Target::RunConfiguration(Box<Listed>)`; `PaletteTab::Configurations`, which is not in `PaletteTab::ALL`, so the search box shows no new tab.

- [ ] **Step 1: Write the failing tests:**
  - `the_button_names_the_last_used_or_opens_the_menu`: "Run…" at first and after the last used was deleted.
  - `the_menu_lists_both_places_and_the_reason_of_a_broken_one`; `without_any_it_says_so`.
  - `opening_the_menu_reads_the_file_again`: an entry added to `.saveslot/run.toml` meanwhile is there.
  - `a_long_name_does_not_push_the_other_buttons_away`: 200 characters at the smallest window width; the search and disconnect buttons are inside the window.
  - `what_was_left_out_of_a_file_is_said_in_the_menu`: the notes of `RunConfigDoc::configs` and of an unreadable file, below their place.
  - `choosing_by_command_lists_only_configurations`, all of them before anything is typed; the arrow keys and Enter run one.
  - `search_everywhere_and_find_action_run_it`: "Run {name}" with the data source's name; choosing it runs it.
  - `the_commands_are_on_the_keymap_page_without_keys_in_every_preset`; a key given to `RunLastConfiguration` runs it.
  - `every_menu_entry_can_be_reached_by_keyboard`.
- [ ] **Step 2:** Run `cargo test -p saveslot-app run_config keymap`. Expected: does not compile.
- [ ] **Step 3: Implement.** The button and its arrow are two buttons side by side; without a last used one there is a single button that opens the menu. The kit builds the entries while it draws, so `refresh` runs in `on_open_change(true)`, which comes first, and the entries only read `listed()`. `open_search` refreshes before it makes the palette. The label is cut with an ellipsis at 180 px and the whole name is in the tooltip. `RunLastConfiguration`, `ChooseRunConfiguration` and `EditRunConfigurations` go into `WORKS_WITHOUT_SERVER`, because the configuration may be for another data source; `SaveAsRunConfiguration` into `NEEDS_SERVER`. "Edit…" and "Save…" open the dialog in Task 7; until then they are not in the menu or the catalogue.
- [ ] **Step 4:** Run `cargo test -p saveslot-app run_config` and `keymap` three times each. Expected: PASS.
- [ ] **Step 5: Commit** `Run configurations from the title bar and search`. Changelog, *Internal*: users cannot make one yet.

### Task 7: Make, edit and delete

**Files:**
- Create: `crates/saveslot-app/src/run_config_dialog.rs`
- Modify: `crates/saveslot-app/src/main.rs`, `main_window/run_config.rs`, `actions.rs`, `keymap/catalogue.rs`, `locales/en-US.ftl`, `run_config_ui_tests.rs`, `keymap_ui_tests.rs` (its counts), `CHANGELOG.md`

**Interfaces:**
- Consumes: `RunConfigs::{save, delete}`, `RunConfig::check`, `QueryTab::as_configuration`, `find_params`, `patterns_for`.
- Produces: `run_config_dialog::open(main: Entity<MainWindow>, start: Start, window, cx) -> Entity<RunConfigDialog>` with `enum Start { List, Edit(Place, Uuid), New(Box<RunConfig>) }`.

- [ ] **Step 1: Write the failing tests:**
  - `a_tab_saved_as_a_configuration_runs_the_same`: open a file, choose schema, mode and values, save, run it from the menu.
  - `the_menu_and_the_two_commands_open_it`; without any configuration the menu holds only these two entries.
  - `a_new_one_goes_into_the_workspace_when_its_file_is_there`, else on this computer.
  - `each_reason_not_to_share_is_shown_before_saving`: the message of every `Unfit` is next to **Save in**, and nothing is written.
  - `the_parameters_come_from_the_script`: from the open tab's text if there is one, else from the file; "saved", "asks each time", "never saved". A secret one has no value field.
  - `a_value_without_its_parameter_is_shown_as_unused_and_can_be_removed`.
  - `null_and_nothing_are_different`: the NULL box saves `{ null = true }`, an empty field saves nothing.
  - `duplicate_gets_its_own_name_and_id`: "{name} copy", then "{name} copy 2".
  - `delete_asks_first`.
  - `a_file_for_another_data_source_is_warned_about`: "This file is set to {source}, so it will not run here."
  - `somebody_elses_change_asks_before_it_is_replaced`; `a_failed_save_keeps_the_dialog_and_what_was_typed`.
  - `leaving_a_changed_one_asks`: another entry chosen, or the dialog closed.
  - `an_engine_without_schemas_has_no_schema_field`; `the_dialog_works_with_the_keyboard_alone`.
  - `save_as_file_first_is_offered_for_a_console_in_a_workspace`.
- [ ] **Step 2:** Run `cargo test -p saveslot-app run_config`. Expected: does not compile.
- [ ] **Step 3: Implement** as an entity shown with `window.open_dialog`, like `param_dialog.rs`. The transaction choices are "As the connection", then `TxMode::label`. **Save and run** saves, closes, then calls `run_configuration`. Reading the script happens in the background; the list of data sources leaves out DDL folders.
- [ ] **Step 4:** Run `cargo test -p saveslot-app run_config` three times, then `keymap`. Expected: PASS.
- [ ] **Step 5: Commit** `Make and edit run configurations`. Changelog, *Added*: "**Run configurations:** save how you run a script (data source, database, schema, transaction mode and parameter values) and run it again with one click from the title bar or search. Keep it on this computer, or share it in the workspace. Passwords and tokens are never saved; SaveSlot asks for them on each run."

### Task 8: A second machine, real servers, documents

**Files:**
- Create: `docs/decisions/ADR-101-run-configurations.md` (check that 101 is still free)
- Modify: `crates/saveslot-app/src/workspace_two_machines_ui_tests.rs`, `run_config_ui_tests.rs`, `docs/user/workspaces.md`, `docs/user/run-sql-file.md`, `CONTEXT.md`, `CLAUDE.md` (next free ADR), `docs/phases/v0.10/phase-17g-run-configurations.md` (a note at "existing script runner" that points to the ADR; no boxes ticked), `CHANGELOG.md`

- [ ] **Step 1: Write the tests:**
  - Extend `a_workspace_opens_on_a_second_machine_with_only_passwords_missing`: a shared configuration made on machine A is listed on B without a problem and runs there; no file under the folder contains the password or the value of a secret parameter.
  - `a_run_is_the_same_as_by_hand_on_every_server`: PostgreSQL, CockroachDB, MySQL and MariaDB, one table `phase17g_<server>` each, dropped at the end. The script creates it, inserts a bound parameter, fails once and goes on, and selects. Results, output and history equal the run by hand. One more check per server: with **Manual**, nothing is committed until **Commit**.
- [ ] **Step 2:** Run both. A failure here is a bug in Tasks 1 to 7: fix it there, with a test that failed first.
- [ ] **Step 3: Write the documents.** The ADR holds: in the editor and not in the background, the limit of 8 MiB, what a shared configuration may not do, two keys for the data source, console numbers. `workspaces.md` gets a section "Run configurations" and `run.toml` under "What to commit"; `run-sql-file.md` says when to use which. `CONTEXT.md` gets **Run configuration**.
- [ ] **Step 4: Check by hand on macOS** in a debug build with its own `SAVESLOT_CONFIG_DIR` and `SAVESLOT_DATA_DIR`: the button at a narrow width in the pixel theme, light and dark; the menu; save a tab; edit with the keyboard; a run that asks; switch to another data source; a broken one. Ask the owner before taking the screen. Windows and Linux run only in CI: say so in the summary.
- [ ] **Step 5:** Run `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` with the test servers, and `./scripts/check-deps.sh`. Expected: all pass. Name every test server that was not set up.
- [ ] **Step 6: Commit** `Document run configurations`. Changelog, *Internal*. Do not tick the phase doc unless the owner asks.
