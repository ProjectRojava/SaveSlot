# Run Configuration Scripts Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A run configuration made from a console keeps its own copy of the script as a file, so closing or editing the console never changes or breaks it.

**Architecture:** `Script::Console` goes; a configuration runs a file or has none. `saveslot-core` turns a configuration's name into file names, `saveslot-store` writes a new file without replacing one, the dialog holds the copied text until Save. The main window offers repairs for a missing script and names the configurations a deletion would break.

**Tech Stack:** Rust 2024, GPUI Kit `=0.12.0`. No new dependency.

**Spec:** `docs/superpowers/specs/2026-12-26-run-configuration-scripts-design.md`

## Global Constraints

- CLAUDE.md applies: no `unwrap`/`expect` on user or file data, no file access while drawing, UI copy in sentence case, `en-US.ftl` for new texts, unused code deleted.
- A file that is there is never overwritten. Nothing is written before **Save** or **Save and run**.
- This computer: `saveslot_store::scratch_dir`. This workspace: the workspace folder itself.
- Work on `v0.10` in this checkout. No commits: the owner has not asked for one. A task ends with its tests green instead.

## Decided while planning

- **The planned path is an ordinary `Script::File` in the form.** Place, sharing rules and the warning about another data source then need no special case. The copied text stands beside it.
- **A name is also taken when an open tab or another configuration uses it,** even if the file is gone from disk. Else a tab with old text would run in place of the new file, or another broken configuration would come back with a different script.
- **A tab whose file is gone is copied,** like a console: using its path would leave the configuration broken.

## Review Focus

1. A tab still open on a trashed `test_query.sql`, then a new configuration of that name: it runs the new text (Task 2).
2. The name gets a file name another program created after the dialog opened: the next number is used, nothing is replaced (Task 2).
3. Saving fails because the configuration was changed meanwhile, then **Replace**: one file is left, not two (Task 2).
4. The script in front is an empty console, or a table is in front: no button that cannot work (Task 3).
5. A folder holding scripts of several configurations goes to the trash: all are named or counted (Task 4).

---

### Task 1: The model without consoles, and file names

**Files:** `crates/saveslot-core/src/run_config.rs`, `run_config/file.rs`, new `run_config/script_name.rs`, `run_config/tests.rs`; `crates/saveslot-store/src/files.rs`, `lib.rs`, `run_configs.rs` (test only)

**Interfaces — produces:**
- `Script::{Inside, File, Gone}`; `Unfit::ConsoleShared` is gone
- `saveslot_core::run_config::script_file_names(name: &str) -> impl Iterator<Item = String> + use<>`: `x.sql`, `x-2.sql`, `x-3.sql`, …
- `saveslot_store::create_text(path: &Path, text: &str) -> Result<(), FileError>`: makes missing folders, `FileError::Exists` when something is there, `TooLarge` above `MAX_TEXT_FILE`

- [x] Tests first: `a_console_of_an_older_build_is_no_script` (loads as `Gone`; `set` drops the key and keeps comments and unknown keys); `a_name_becomes_file_names` (`test_query` → `test_query.sql`, `test_query-2.sql`; `a/b: c` → `a-b- c.sql`; `.hidden` → `hidden.sql`; `report.sql` → `report.sql`; `???` and `""` → `script.sql`; `con` and `NUL.x` → `_con.sql`, `_NUL.x.sql`; `Отчёт` stays); a property test: any name gives one path component, not hidden, at most 255 bytes, no reserved character; `a_new_file_never_replaces_one`.
- [x] `cargo test -p saveslot-core run_config` and `-p saveslot-store files`: fail, then pass after the change.

### Task 2: Save a console's script as a file

**Files:** `crates/saveslot-app/src/run_config_dialog.rs`, `run_configs.rs`, `main_window.rs`, `main_window/run_config.rs`, `locales/en-US.ftl`, `run_config_ui_tests.rs`

**Interfaces — produces:**
- `run_configs::ScriptCopy { from: String, text: String }`, `run_configs::TabScript { File(PathBuf), Copy(ScriptCopy) }`
- `Start::New(Box<RunConfig>, Option<ScriptCopy>)`
- `MainWindow::script_of(&self, tab: &MainTab, cx) -> Result<TabScript, String>`: the error is the text to show
- `RunConfigDialog::use_script(&mut self, TabScript, window, cx)`

- [x] Tests first: `a_console_is_saved_as_a_file_of_its_own` (edit and close the console, run: the saved text runs, the console kept its text and title); `cancelling_writes_nothing`; `a_failed_save_leaves_no_file`; `a_taken_file_name_gets_a_number`; `the_file_goes_where_the_configuration_goes` (name and place change the line, workspace writes into the folder); `a_folder_set_elsewhere_is_said_before_saving`; `an_empty_console_is_not_saved`; the first three lines of Review Focus.
- [x] Remove `console_became_file`, `console_closed`, `consoles_left`, `run_console`, `tab_of_console`, **Save as file first…** and their texts. Replace the tests of consoles as scripts.
- [x] `cargo test -p saveslot-app run_config` passes.

### Task 3: Repairs

**Files:** the same, without `main_window.rs`

**Interfaces — produces:** `Listed::script_missing: bool`; `MainWindow::script_in_front(&self, source: SourceRef, cx) -> Option<(String, TabScript)>` with the tab's title

- [x] Tests first: `a_missing_script_offers_the_tab_in_front_and_a_file` (both open the dialog filled in, everything else kept, nothing written; then Save repairs it); `the_tab_in_front_is_offered_only_where_it_can_help` (another data source, an empty console, no tab); `other_reasons_offer_only_edit`; `the_dialog_offers_the_same_when_the_script_is_missing`.
- [x] The question gets its own footer in the key context `AlertDialogButtons` (ADR-013): Cancel, Edit…, Choose file…, Use the script in ….

### Task 4: Warn in Files

**Files:** `run_configs.rs`, `main_window.rs`, `en-US.ftl`, tests

**Interfaces — produces:** `RunConfigs::using(&self, path: &Path) -> Vec<String>`: names of those whose script is `path` or under it

- [x] Test first: `the_trash_question_names_the_configurations` (one, a folder with five: three names and "2 more", none: no line; after deleting, the configuration says its file is gone).

### Task 5: Documents and the whole check

- [x] ADR-101 (points 5, 8, 10, Rejected, Consequences), `docs/user/workspaces.md`, `docs/user/interface.md` if it names consoles, `CONTEXT.md`, phase 17g, a pointer in the first spec, `CHANGELOG.md`.
- [x] `cargo fmt --all`; `cargo clippy --workspace --all-targets -- -D warnings`; `cargo test --workspace` with the test servers; the run configuration suite three times; `./scripts/check-deps.sh`.
