# External Tools and Settings Archive Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Run your own programs on the file, selection or data source in front of you, and carry a whole setup to another computer in one file without passwords.

**Architecture:** `saveslot-core` holds the tool, its placeholders and its file, the archive's form, and how connections are matched. `saveslot-store` reads the setup as one value, compares it with an archive and works out the new file texts without touching a file; one function then writes them all or none. `saveslot-pg::run_tool` runs the program; `saveslot-app` has the two dialogs, the settings page and the search rows.

**Tech Stack:** Rust 2024, GPUI Kit `=0.12.0`, `toml`, `toml_edit`, tokio (only in `saveslot-pg`). No new dependency.

**Spec:** `docs/superpowers/specs/2026-12-26-external-tools-and-settings-archive-design.md`

## Global Constraints

- CLAUDE.md applies: no `unwrap`/`expect`/failing index on file or program data, no file access while drawing, texts in `en-US.ftl` in sentence case, unused code deleted, engine differences through `Capabilities` and the profile, never `EngineKind` in the UI.
- Never through a shell. The password is never a placeholder, argument, environment variable or part of the archive.
- An import never deletes an item. A connection here never loses its production tag (own or from its folder), read-only or TLS.
- Names in files, frozen in v0.10: `tools.toml` with `[[tool]]`, `name`, `program`, `arguments`, `folder`, `output` (`tasks`, `console`); the archive with `version`, `needs`, `made_by`, `[settings]`, `[files]`, `[[tool]]`, `[[connection]]`, `[[folder]]`. Both `version = 1`, `needs = "0.10.0"`.
- Limits: output for a console 8 MiB; archive 16 MiB; theme 1 MiB; extractor 256 KiB; selection shown in the log 200 characters; five folders in `before-import/`.
- Messages about a secret name the place, never the value. SaveSlot's log has a tool's name and exit code only.
- Tests use temporary folders and programs, never the real config folder.
- Work on `v0.10` in this checkout, no worktree. No commits: a task ends with its tests green. `CHANGELOG.md` changes in the same task as the code.
- Run independent test suites side by side after one shared build.

## Decided while planning

- **A client certificate and connection options are looked at first too.** The design lists scripts, `SET` lines, server options and password sources. Workspaces also refuse client certificates and every option but CockroachDB's `--cluster=` (ADR-085), so the archive uses that same rule.
- **A folder can carry the production tag.** Moving a connection out of a red folder would take its warning away. If a connection counts as production here and would not after the update, its folder and colour stay. Folders that are here keep their colour.
- **`editor.colors` is merged colour by colour,** or an import would delete own colours. The three map settings are one item under "Look at these first".
- **Names that mean a secret are only looked for in connections, tools and settings.** A command called `…Token…` in a keymap, or `token` in a theme, is not a secret and must not block an export. `mysql.allow_rsa_password_exchange` is an option's name and is let through. All text is still searched for keys, URLs with a password and the like.
- **Shortcuts:** the file goes in whole. An import takes what it says to this system, and names the sections of other systems it left.
- **Background Tasks opens by itself only for tools that write there.** Over a new console it would be in the way.
- **After the program ends, its output is read for two more seconds.** A tool that starts a window and ends would otherwise look as if it ran for ever.
- **Output that is not UTF-8 no longer stops the reading.** Today a line with a wrong byte ends it, and the program then waits for a full pipe. This also helps dump and restore.
- **Connection variables such as `PGPASSWORD` are not passed on,** as for dump and restore.

## Review Focus

1. A tool that starts a program in the background and ends, prints bytes that are not UTF-8, or prints without line ends: the task ends, and shows the text (Task 2).
2. A selection that begins with `-`, holds line ends or is larger than the system allows: it arrives as one argument, or the notice says the program could not be started (Tasks 1, 2).
3. An archive with the id of a connection here and another server: it comes in as new, and the saved password is not used (Task 5).
4. `themes/../../x.json`, `CON.toml`, `Mine.JSON` beside `mine.json`, and a config file that is a link: nothing is written outside its folder, and a link stays a link (Tasks 4, 6).
5. A config file changed by hand, or by a second SaveSlot, between preview and import; a full disk in the middle of it: the new preview is shown, or everything is as it was (Task 6).

---

## Part 1: External tools

### Task 1: The tool, its placeholders and its file

**Files:** create `crates/saveslot-core/src/external_tool.rs`, `external_tool/file.rs`, `crates/saveslot-store/src/tools.rs`; modify both `lib.rs`, `crates/saveslot-store/src/newer.rs` (add the format)

**Interfaces — produces** (`saveslot_core::external_tool`):

```rust
pub struct ExternalTool { pub name: String, pub program: String, pub arguments: Vec<String>, pub folder: String, pub output: ToolOutput }
pub enum ToolOutput { #[default] Tasks, Console }
pub enum Placeholder { File, FileDir, Selection, Host, Port, Db, User }   // ALL, name(): "FILE", …, "DATASOURCE_USER"
pub enum ToolProblem { NoName, NameTaken, NoProgram, PlaceholderInProgram, Unknown(String), FolderNotFull, Nul, Secret { argument: usize } }
impl ExternalTool {
    pub fn check(&self, others: &[&str]) -> Result<(), ToolProblem>;
    pub fn uses(&self, p: Placeholder) -> bool;
    pub fn expand(&self, values: &Values) -> Result<Expanded, Missing>;
}
pub struct Values(BTreeMap<Placeholder, Result<String, String>>);   // a value, or why there is none
pub struct Expanded { pub arguments: Vec<String>, pub folder: Option<String>, pub shown: String }
pub struct Missing { pub placeholder: Placeholder, pub why: String }

pub struct ToolsDoc;   // like RunConfigDoc: new, parse, is_newer, tools() -> (Vec<ExternalTool>, Vec<String>), to_text
impl ToolsDoc { pub fn set(&mut self, was: Option<&str>, tool: &ExternalTool); pub fn remove(&mut self, name: &str); }
```

In the store: `Store::load_tools(&self) -> LoadedTools { tools, notes }` and `Store::change_tools(&self, change: impl FnOnce(&mut ToolsDoc)) -> Result<(), StoreError>`, both as in `run_configs.rs`.

`shown` is the program and arguments for the log's first line: an argument with a space in quotes, the selection's value cut after 200 characters with `…`. It is for reading, never for running.

- [ ] **Step 1: Failing tests in core:**
  - `each_placeholder_becomes_its_value_in_one_argument`: `--in=$FILE` with `/a b/it's.sql` → `--in=/a b/it's.sql`; `${FILE}_backup`; `$$5` → `$5`; `$FILE_DIR` is not `$FILE` followed by `_DIR`
  - `values_are_put_in_once`: selection `$FILE $$` stays so (also a property test over any text and any tool)
  - `a_selection_is_one_argument` (Review Focus 2): `-- x\n"y"` and an empty argument list beside it → exactly one argument
  - `a_missing_value_names_the_placeholder`; `only_placeholders_that_are_used_are_asked_for`
  - `check_refuses`: each `ToolProblem`; `$HOME`, `$FILENAME`, `${FILE` and a lone `$` are `Unknown`; names differ without regard to capitals; `--password=x`, `--password` followed by `x`, and `postgres://u:p@h/d` are `Secret`; `--password` followed by `--quiet`, and `--no-password`, are fine
  - `a_folder_is_a_full_path_or_starts_with_a_placeholder`: `/x`, `C:\x`, `$FILE_DIR/out` and empty are fine; `out` and `~/x` are not
- [ ] **Step 2: Failing tests for the file:** `tools_round_trip`; `a_change_keeps_comments_and_unknown_keys`; `renaming_keeps_the_entry`; `an_entry_that_cannot_be_read_is_named_and_kept`; `a_newer_file_is_left_alone` (also `newer_files()` names it); `a_password_in_an_argument_is_not_written`.
- [ ] **Step 3:** `cargo test -p saveslot-core external_tool` and `-p saveslot-store tools` fail; implement; both pass; clippy for both.

### Task 2: Running a program

**Files:** modify `crates/saveslot-pg/src/tools.rs`, its callers in `dump_dialog.rs`; create `crates/saveslot-pg/src/bin/tool_probe.rs` only if a test cannot use a script (Windows)

**Interfaces — produces:**

```rust
pub enum ToolStdout { Lines, Keep { limit: Option<usize> } }     // replaces capture_stdout: bool
pub struct ToolCommand { …, pub stdout: ToolStdout, pub folder: Option<PathBuf>, pub linger: Option<Duration> }
pub fn find_program(program: &str) -> Option<PathBuf>;           // looks at files: call it off the main thread
```

`find_program`: a full path must be a file; a name is looked for with `search_dirs` in `PATH` and `/opt/homebrew/bin`, `/usr/local/bin`, `/usr/bin`, leaving out entries of `PATH` that are not full paths. It must be executable; on Windows `.exe`, `.cmd` and `.bat` are tried. A relative path with a separator is not found.

- [ ] **Step 1: Failing tests** (`tests/external_tool.rs`, with a small script in a temporary folder):
  - `arguments_arrive_as_they_were_given`: spaces, `"`, `'`, `*`, `$HOME`, an empty one, `-x`, a line end
  - `it_runs_in_the_folder` ; `a_folder_that_is_not_there_is_named`; `its_input_is_empty` (`cat` ends at once)
  - `it_gets_no_connection_variables`: `PGPASSWORD` set for the test process is not in the program's environment
  - `bytes_that_are_not_utf8_do_not_stop_it`: `\xff`, then 200 KiB of lines → all lines arrive, exit 0
  - `a_line_without_an_end_comes_in_pieces`: 3 MiB without `\n` → `Line`s of at most 64 KiB, cut at character boundaries
  - `a_program_left_in_the_background_does_not_hold_it` (`sleep 30 & exit 0`, linger 2 s → `Exit(0)` within 5 s)
  - `kept_output_has_a_limit`: over the limit → the program is stopped, and the error says "more than 8 MiB"
  - `an_argument_that_is_too_large_says_so`: 8 MiB → `error` is set, no crash
  - `kill_stops_it`, also while it lingers
  - `a_name_is_found_in_path_and_the_usual_folders`; `a_name_is_not_looked_for_in_the_current_folder`
- [ ] **Step 2:** `cargo test -p saveslot-pg --test external_tool` fails; implement; passes three times.
- [ ] **Step 3:** The dump and restore tests still pass on the test servers (`cargo test -p saveslot-pg tools`, `-p saveslot-app -- dump restore`); clippy.

### Task 3: Settings page, search and running

**Files:** create `crates/saveslot-app/src/tools_page.rs`, `main_window/external_tool.rs`, `external_tool_ui_tests.rs`; modify `settings_view.rs`, `palette.rs`, `main_window.rs`, `actions.rs`, `keymap/catalogue.rs`, `query_tab/file.rs`, `task_list.rs`, `crates/saveslot-core/src/tasks.rs`, `notify.rs` (a notice with one button), `locales/en-US.ftl`

**Interfaces — consumes** Tasks 1, 2. **Produces:**

- `Page::Tools` after Keymap, label "External tools", with `Entity<ToolsPage>` like `KeymapPage`: `changed() -> usize`, `problem() -> Option<…>`, `save(&mut self, cx) -> Result<(), StoreError>`. Only differences are saved, so tools added to the file meanwhile stay.
- `Target::ExternalTool(Box<ExternalTool>)`, `PaletteTab::Tools`, actions `RunExternalTool` ("Run external tool…") and `EditExternalTools` ("Edit external tools…").
- `TaskKind::Tool`, label "Tool"; `open_task_log(id, window, cx)`, which opens Background Tasks with that log unfolded.
- `QueryTab::save_file_then(then: AfterSave, window, cx)`: `then` runs once, only after the file was saved; it is dropped on **Cancel** and on an error.
- `MainWindow::run_external_tool(&ExternalTool, window, cx)`.

Rules: only a tool that uses `$FILE` or `$FILE_DIR` asks about unsaved changes. `$FILE` of a file that is gone from disk is refused. `$DATASOURCE_DB` is the tab's database. When a tool ends, every open file tab looks at its file again (`check_disk`). The folder in order: the tool's, the file's, the workspace's, home. A name in search counts as in ADR-101, point 11, sharing its code with run configurations.

Texts: "{ $tool } did not run"; "It uses { $placeholder }, but { $why }"; "the tab in front is not a saved file"; "nothing is selected"; "{ $source } has no { $what }"; "{ $program } was not found. Give its full path in Settings → External tools."; "Save { $file } first?" / "{ $tool } reads the file on disk, which does not have your changes yet." / **Save and run**; "{ $tool } failed with exit code { $code }" / **Show output**; "A tool never gets the password."

- [ ] **Step 1: Failing UI tests for the page:** `a_tool_is_added_and_saved`; `each_line_is_one_argument` (`a b`, an empty line, `"c"` → `["a b", "\"c\""]`); `a_problem_is_shown_at_its_field_and_nothing_is_saved` (other settings neither); `a_tool_is_renamed_copied_and_deleted`; `cancel_changes_nothing`; `a_tool_added_to_the_file_meanwhile_stays`; `search_in_settings_finds_the_page`; `it_works_with_the_keyboard`.
- [ ] **Step 2: Failing UI tests for running** (on SQLite, so they always run): `a_tool_runs_from_search_with_the_file_and_data_source` (the phase's exit criterion); `it_is_listed_before_actions_only_when_it_fits_better`; `the_second_click_of_a_double_click_runs_nothing`; `unsaved_changes_ask_first` (Save and run → the program sees the new text; Cancel → no program); `a_file_changed_on_disk_asks_before_it_is_overwritten`, and Cancel there runs nothing; `each_missing_value_is_named`; `the_tasks_window_opens_with_the_log`; `output_goes_to_a_new_console_and_nothing_runs`; `a_failed_program_opens_no_console_and_says_so`; `cancel_stops_the_program`; `quitting_names_a_running_tool`; `a_file_the_tool_changed_shows_its_new_text`, inside a workspace and outside one; `the_log_file_has_no_arguments`; `a_program_that_is_not_there_is_named`.
- [ ] **Step 3:** `cargo test -p saveslot-app -- external_tool settings keymap` fails; implement; passes three times; clippy. Changelog: "**External tools:** run your own programs on the file, selection or data source in front of you, from search. Set them up in Settings → External tools."

---

## Part 2: The settings archive

### Task 4: The archive's form and the check for secrets

**Files:** create `crates/saveslot-core/src/archive.rs`, `archive/form.rs`, `archive/check.rs`, `archive/names.rs`

**Interfaces — consumes** `ExternalTool`. **Produces** (`saveslot_core::archive`):

```rust
pub enum Section { Settings, Keymap, CodeStyle, Inspections, Templates, Extractors, Themes, Tools, DataSources }   // ALL, in this order
pub struct Archive {
    pub made_by: String,
    pub settings: BTreeMap<String, toml::Value>,        // "section.key"; colours as "editor.colors.dark.string"
    pub files: BTreeMap<ConfigFile, String>,
    pub tools: Vec<ExternalTool>,
    pub connections: Vec<ConnectionProfile>,
    pub folders: Vec<FolderMeta>,
}
/// keymap.toml, code-style.toml, inspections.toml, or a plain name in templates/, extractors/ or themes/.
pub struct ConfigFile;
impl ConfigFile { pub fn parse(path: &str) -> Result<Self, String>; pub fn section(&self) -> Section; pub fn path(&self) -> &str; }
pub fn read(text: &str) -> Result<(Archive, Vec<String>), ArchiveError>;      // the strings: what was not understood
pub enum ArchiveError { NotAnArchive, Damaged(FormatError), Newer { needs: Option<String> } }
impl Archive { pub fn to_text(&self) -> String; pub fn check(&self) -> Result<(), Found>; pub fn count(&self, s: Section) -> usize; }
pub struct Found { pub section: Section, pub item: String, pub what: &'static str }
```

`version` and `needs` are read before anything else, as in `newer.rs`. Connections are written with `SavedProfile` and read through `complete_saved_profile`.

- [ ] **Step 1: Failing tests:**
  - `an_archive_round_trips` (property test: any texts, also with `'''`, `\r\n`, control characters and emoji)
  - `a_name_must_be_plain` (Review Focus 4): refused are `themes/../x.json`, `themes/a/b.json`, `/x.json`, `themes\\x.json`, `themes/CON.json`, `themes/.x.json`, `themes/x.txt`, `themes/x.json.`, `connections.toml`; `themes/Mein Thema.json` is fine
  - `a_newer_archive_is_refused_with_its_version`, also when its other values cannot be parsed; `another_toml_file_is_not_an_archive`; `one_damaged_connection_does_not_cost_the_others`; `unknown_keys_are_named`
  - `each_kind_of_secret_is_found_in_each_section`: a table of section × secret; startup scripts with `ALTER ROLE a PASSWORD 'x'` and `IDENTIFIED BY 'x'`, in any case and across lines; the message has the item and not the value
  - `what_only_sounds_like_a_secret_passes`: a command `ShowToken`, a theme's `token`, the option `mysql.allow_rsa_password_exchange`, `op://work/reports/password`, `PASSWORD NULL`, `-- the password is asked for`
- [ ] **Step 2:** `cargo test -p saveslot-core archive` fails; implement with `check_secrets` (a name without `.toml` for texts where names do not count) and `tokenize` for scripts; last, the written text is searched line by line once more; passes; clippy.

### Task 5: Matching and merging connections

**Files:** create `crates/saveslot-core/src/archive/connections.rs`, `archive/connections_tests.rs`; modify `workspace.rs` (split `sanitise` into parts that can be named), `foreign/review.rs` (share `free_name`)

**Interfaces — produces:**

```rust
pub struct Incoming { pub theirs: ConnectionProfile, pub fate: Fate, pub careful: Vec<CarefulPart>, pub notes: Vec<String> }
pub enum Fate { New, Update { ours: Uuid, changes: Vec<FieldChange> }, Same { ours: Uuid }, Twice }
pub struct FieldChange { pub field: &'static str, pub from: String, pub to: String }
pub enum CarefulPart { PasswordSource, StartupScript, SessionSets, Options, ClientCertificate }   // only on New
impl CarefulPart { pub fn shown(self, p: &ConnectionProfile) -> String; }                         // whole, never cut
pub fn match_connections(theirs: &[ConnectionProfile], their_folders: &[FolderMeta], ours: &[ConnectionProfile], folders: &[FolderMeta]) -> Vec<Incoming>;
pub fn merge_connections(incoming: &[Incoming], ticked: impl Fn(usize, CarefulPart) -> bool, their_folders: &[FolderMeta], ours: &[ConnectionProfile], folders: &[FolderMeta]) -> (Vec<ConnectionProfile>, Vec<FolderMeta>);
```

Matching runs over the whole list in three rounds, each connection here used once: same id and `same_target`; `same_target` and the same name; `same_target`. An update changes name (if free), folder, colour, `connect_timeout`, the timeouts and keep-alive of `session`, and `visibility`. Any other difference is a note: "TLS stays as it is here". Without its tick a part gets its default; a password source becomes the keychain.

- [ ] **Step 1: Failing tests:**
  - `a_copied_id_with_another_target_is_new` (Review Focus 3): host, port, user, database, proxy and SQLite path each; the new id is in neither list
  - `a_password_saved_here_is_not_used_for_it`: with a `MemorySecretStore`, no merged profile with another target has an id that finds a secret
  - `the_same_target_is_an_update_whatever_its_id`; `two_users_on_one_database_are_two`; `two_with_one_target_find_their_names_first`; `a_second_one_like_it_is_left_out`
  - `a_connection_never_becomes_less_careful` (property test): over any two lists, each connection here has the same effective production tag or a stronger one, and the same read-only, TLS, sign-in, options and scripts as before
  - `it_stays_in_its_production_folder`; `a_folder_here_keeps_its_colour`; `missing_folders_come_along`
  - `nothing_is_removed` and `twice_is_the_same_as_once` (property tests), the latter with names that were taken and got a number
  - `parts_without_a_tick_are_left_out`: one test over all five
- [ ] **Step 2:** `cargo test -p saveslot-core archive::connections` fails; implement; it and the `workspace` and `foreign` tests pass; clippy.

### Task 6: Comparing, exporting and importing

**Files:** create `crates/saveslot-store/src/archive.rs`, `archive/{setup,compare,merge,apply}.rs`, `archive_tests.rs`; modify `settings.rs`, `connections.rs` (their text apart from writing it)

**Interfaces — consumes** Tasks 1, 4, 5. **Produces** (`saveslot_store`):

```rust
/// Everything an import can change, as it is on disk. Reading it changes no file.
pub struct Setup;
impl Store { pub fn read_setup(&self, os: Os, catalogue: &'static Catalogue) -> Setup; }
impl Setup {
    pub fn archive(&self, sections: &BTreeSet<Section>) -> Archive;
    pub fn problems(&self) -> &[(Section, String)];                   // "keymap.toml cannot be read: …"
}
/// Whether a text of this section can be used, from the app.
pub type Judge<'a> = &'a dyn Fn(Section, &str) -> Result<(), String>;
pub fn compare(archive: &Archive, setup: &Setup, judge: Judge) -> Preview;
pub struct Preview { pub sections: Vec<SectionPreview>, pub careful: Vec<Careful> }
pub struct SectionPreview { pub section: Section, pub items: Vec<Item>, pub same: usize, pub left_out: Vec<(String, String)> }
pub struct Item { pub title: String, pub change: Change, pub note: Option<String> }
pub enum Change { New(String), Value { from: String, to: String }, Text { from: String, to: String } }
pub enum CarefulId { Tool(String), Connection(usize, CarefulPart), Guard, Map }
pub struct Careful { pub id: CarefulId, pub title: String, pub text: String }
pub struct Ticks { pub sections: BTreeSet<Section>, pub careful: BTreeSet<CarefulId> }
pub fn merged(archive: &Archive, setup: &Setup, judge: Judge, ticks: &Ticks) -> Result<Merged, StoreError>;
pub struct Merged { pub files: BTreeMap<String, String>, pub report: Report }      // path in the config folder → new text
impl Store {
    pub fn export_archive(&self, path: &Path, archive: &Archive) -> Result<(), ExportError>;   // ExportError::Secret(Found)
    pub fn read_archive(&self, path: &Path) -> Result<(Archive, Vec<String>), ImportError>;
    pub fn import(&self, merged: &Merged, seen: &Setup) -> Result<Option<PathBuf>, ImportError>;   // the folder with the copies
}
pub enum ImportError { Changed(Setup), Read(…), Write { path: PathBuf, source: …, put_back: bool } }
```

- Left out of the settings: `advanced.pg_tools_dir`, `advanced.mysql_tools_dir`, `[keybindings]`, and every value that is the default. A value that `sanitized()` would change is not imported, with its reason.
- `Guard` holds rules whose action is weaker than now (Allow < Confirm < Block) by `GuardRules::action`; stricter ones are ordinary items. `Map` holds the three map settings if the address differs and is not empty.
- A tool that `check()` refuses, or a connection that `validate()` refuses for another reason than a missing file, is left out and named. Tools match by name without regard to capitals.
- `Guard`, `Map` and tools need no section tick, and **Tools** has no line among the sections. The parts of a connection need **Data sources**.
- Code style and inspections are merged key by key with `toml_edit`, so comments here stay; the result is judged again. Without a file here the text is taken as it is.
- A file that is a link, belongs to a newer SaveSlot or cannot be read is left out and named, and its section with it.
- `import` reads the setup again and compares the texts, copies what will change, writes with `atomic_write`, and on an error puts back what was written and removes what was new. New folders and files are for the user only on Unix, the archive too.

- [ ] **Step 1: Failing tests:**
  - `a_setup_comes_back_on_an_empty_computer`: every section filled; export, import with every tick → the same setup, apart from the ids of connections
  - `importing_twice_changes_nothing`; `nothing_is_ever_removed` (property tests over two setups and any ticks)
  - `only_ticked_sections_change`: for each section alone, the other files keep their bytes
  - `nothing_careful_comes_in_without_its_tick`: for each `CarefulId`
  - `comments_here_stay`; `own_colours_are_merged_one_by_one`; `a_weaker_guard_rule_is_careful_and_a_stricter_one_is_not`; `sections_of_other_systems_are_named`
  - `a_file_that_cannot_be_used_is_named` for style, inspections, template and theme; `limits_hold`
  - `names_that_differ_in_capitals_are_one_file` (Review Focus 4); `a_link_is_not_replaced` (Unix)
  - `a_change_meanwhile_stops_it` (Review Focus 5), for each file, with nothing written; `a_failed_write_puts_everything_back` (a folder in the way of the third file)
  - `five_copies_are_kept`, and other folders beside them stay; `a_newer_file_here_is_left_alone`; `reading_the_setup_moves_no_damaged_file`
  - `an_export_with_a_secret_writes_no_file`, and an archive that was there keeps its text; `an_archive_that_is_too_large_is_refused`
- [ ] **Step 2:** `cargo test -p saveslot-store archive` fails; implement; the whole store suite passes; clippy.

### Task 7: The two dialogs

**Files:** create `crates/saveslot-app/src/archive_dialogs.rs`, `archive_dialogs/{export,import}.rs`, `archive_ui_tests.rs`; modify `settings_view.rs`, `connection_manager.rs`, `actions.rs`, `keymap/catalogue.rs`, `app_view.rs`, `locales/en-US.ftl`

**Interfaces — consumes** Task 6. **Produces** actions `ExportSettings` and `ImportSettings`, on every window as `OpenSettings` is; `ConnectionManager::reload_own(&mut self, cx)`; `fn setup_changed(window, cx)`, which reads settings, keymap, themes, extractors and connections again and applies them as at the start.

- The wireframes the owner approved give the layout: sections with counts; **Look at these first** in a frame of its own, none ticked, with **Tick all**; commands and scripts whole, in the code font, scrolling after ten lines; "Nothing of yours is deleted."; a summary with what was left out and **Open folder**.
- Reading and comparing run in the background. **Import** stays off while nothing is ticked.
- A text that changes has **Compare**, which opens the existing comparison view; on closing it the preview is there as it was, with its ticks.
- A new connection says "not on this computer" for a certificate, SQLite file or folder that is missing, and "without TLS" where that is so.
- From Settings, both are refused while it has unsaved changes: "Save or cancel your changes in Settings first." Otherwise the Settings window closes and the dialog opens.
- An import is also refused while a connection is being edited, since saving that form would write the old connection back: "Save or close the connection you are editing first."

- [ ] **Step 1: Failing UI tests:** `everything_is_ticked_for_an_export`; `a_section_that_is_not_ticked_is_not_in_the_file`; `a_secret_stops_the_export_and_names_the_place`; `the_preview_changes_nothing`; `sections_are_ticked_and_careful_things_are_not`; `the_whole_command_is_shown`; `ticked_sections_are_imported_and_the_rest_stays` (the phase's exit criterion); `a_connection_without_its_careful_tick_asks_for_its_password`; `an_open_connection_stays_connected`; `the_theme_and_shortcuts_apply_at_once`; `a_change_meanwhile_shows_the_new_preview`, with a line that says why; `the_summary_names_what_was_left_out`; `it_is_refused_with_unsaved_settings`; `it_is_refused_while_a_connection_is_edited`; `an_archive_of_a_newer_saveslot_says_which_version_it_needs`; `it_works_with_the_keyboard`; `long_lists_scroll_and_the_buttons_stay`.
- [ ] **Step 2:** `cargo test -p saveslot-app -- archive settings connection_manager` fails; implement; passes three times; clippy. Changelog: "**Export and import settings:** take your settings, shortcuts, themes, templates, tools and connections to another computer in one file, without passwords. An import shows what it would change and never deletes anything of yours."

### Task 8: Documents and the whole check

- [ ] ADR-104 (external tools: a list and no shell, no password, no tools in a workspace, why Background Tasks) and ADR-105 (the archive: its form and what raises its version, among it any embedded form; merging only; ids and saved passwords; what is looked at first; the frozen names). Next free number in `CLAUDE.md`: 106.
- [ ] `docs/user/customization.md`: both parts, the placeholder table, `tools.toml`, what the archive holds and leaves out, that **Cancel** ends only the program itself. `docs/user/settings.md`: the files and `before-import/`. Phase 17k: link the plan, Background Tasks for the Output window, "new console", inspections; tick nothing. `docs/roadmap.md` CU-5: the placeholders as built. `CHANGELOG.md`, with `### Internal`, and under **Fixed**: "Dump and restore no longer stop when a program prints text that is not UTF-8."
- [ ] Start the test servers (`docker compose -f dev/docker-compose.yml --profile secure --profile seeded up -d --wait`) and set the ten variables of CLAUDE.md. `cargo fmt --all`; `cargo clippy --workspace --all-targets -- -D warnings`; `cargo test --workspace`, built once and then run in parts side by side where they do not share a server; `external_tool`, `archive` and `settings_ui` three times; `./scripts/check-deps.sh`. Look for tests that compare paths as text or need a Unix shell: Windows has neither.
- [ ] **Look at it** in a real window with `SAVESLOT_CONFIG_DIR` set to a temporary folder: set up and run a tool for each output, one that fails, one that is cancelled; export, change some things, import; the preview on a light, a dark and a high-contrast theme and in a small window. Name in the report what was not looked at.
