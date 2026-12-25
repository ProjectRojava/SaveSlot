# DDL folder data sources Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A folder of `.sql` DDL files opens as a data source: browsed in the explorer, completed against, compared with live databases, and never run.

**Architecture:** A profile with a `ddl` table opens a `SessionHandle` that has no server: it answers structure questions from a model it is handed and refuses everything else. The app reads the folder (`saveslot-store`), builds the model (`saveslot-schema::read_ddl`) and hands it over, again after each change on disk. One new capability, `RUNS_STATEMENTS`, decides what the UI hides.

**Tech Stack:** Rust 2024, GPUI Kit, `toml`/`toml_edit`, `notify` (through `saveslot_store::Watcher`). No new dependency.

**Spec:** `docs/superpowers/specs/2026-12-25-ddl-folder-data-sources-design.md`

## Global Constraints

- Nothing runs: the session refuses every statement, edit, load and schema change, whatever the UI does.
- Refusal text, exactly: `{name} is a folder of DDL files, so nothing runs here.`
- What needs a server is hidden, not greyed.
- The UI asks `Capabilities`, never the engine (`scripts/check-deps.sh`). `profile.ddl` may be read only by the connection form, the connection list and the code that loads the folder.
- `saveslot-pg` and `saveslot-store` do not depend on `saveslot-schema`.
- `connections.toml`: version 2, `needs = "0.10.0"`. `workspace.toml`: format 2 only once it holds a DDL folder.
- Existing `workspace::secret_key` values do not change.
- The folder is never written to. Links are not followed. More than 32 MB of `.sql` is refused.
- No file or model work on the UI thread. No `unwrap`/`expect` on file or user data.
- New UI strings live in `crates/saveslot-app/locales/en-US.ftl`, sentence case, plain language.
- Every task adds its line to `CHANGELOG.md` under `## [Unreleased]`, in the same commit. One or two short sentences, as `CLAUDE.md` says. Until Task 12 it goes under `### Internal`, since the feature cannot be used before then.
- Commits go to the local `v0.10` branch, without a worktree. Stage by path: another session may be working in this checkout. Pushing needs the owner's word.
- Before each commit: `cargo fmt --all` and `cargo clippy --workspace --all-targets -- -D warnings`.

## Review Focus

1. A file saved by a Windows editor (byte-order mark, CRLF): its first statement is read and line numbers are right (Task 4).
2. The same object defined in two files: the first stays, the second is a problem with its own file and line, and opening goes to the first (Task 3).
3. An empty folder, or one where nothing could be read: the window opens with an empty explorer and says so, rather than failing to connect (Task 6).
4. `git checkout` moves a whole subfolder in or out, so the watcher reports only the folder: the model still follows (Task 6).
5. The data source is renamed: the window shows the new name, and its virtual keys, mappings and drafts stay, because the database name they are stored under does not change (Task 7).

---

### Task 1: The profile and the capability

**Files:**
- Modify: `crates/saveslot-core/src/profile.rs`, `crates/saveslot-core/src/engine.rs`, `crates/saveslot-core/src/lib.rs`, `CHANGELOG.md`

**Interfaces:**
- Produces:
  - `pub struct DdlSettings { pub path: PathBuf, pub schema: Option<String>, pub read_first: Vec<String> }` (serde; the last two skipped when empty)
  - `ConnectionProfile.ddl: Option<DdlSettings>` (serde default, skipped when `None`)
  - `ConnectionProfile::ddl_folder(name: impl Into<String>, dialect: EngineKind, settings: DdlSettings) -> Self`: `engine = dialect`, `database = name`, `auth = AuthMethod::None`, `read_only = true`
  - `DdlSettings::default_schema(&self, dialect: EngineKind) -> String`: `schema`, else the dialect's own
  - `Capabilities::RUNS_STATEMENTS` (`1 << 62`), in every `EngineKind::capabilities()`
  - `pub const fn Capabilities::ddl_folder(dialect: EngineKind) -> Self`: `SCHEMAS` where the dialect has it, else nothing
  - `pub fn nothing_runs_here(name: &str) -> String`, the refusal text

- [ ] **Step 1: Write the failing tests** in `profile.rs` and `engine.rs`:

```rust
#[test]
fn a_ddl_folder_profile_round_trips_and_other_profiles_do_not_mention_it() {
    let p = ConnectionProfile::ddl_folder("Shop schema", EngineKind::MySql, DdlSettings {
        path: "/code/shop/db".into(),
        schema: Some("shop".into()),
        read_first: vec!["types.sql".into(), "tables/".into()],
    });
    let text = toml::to_string(&p).unwrap();
    assert!(text.contains("[ddl]"), "{text}");
    assert_eq!(toml::from_str::<ConnectionProfile>(&text).unwrap(), p);
    assert_eq!((p.summary().as_str(), p.database.as_str()), ("/code/shop/db", "Shop schema"));
    assert!(!toml::to_string(&ConnectionProfile::new("x")).unwrap().contains("ddl"));
}

#[test]
fn a_ddl_folder_is_checked_before_it_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let make = |dialect, path: &Path, schema: Option<&str>, first: &[&str]| {
        ConnectionProfile::ddl_folder("x", dialect, DdlSettings {
            path: path.into(),
            schema: schema.map(Into::into),
            read_first: first.iter().map(|s| s.to_string()).collect(),
        }).validate().map_err(|e| e.to_string())
    };
    assert_eq!(make(EngineKind::Postgres, dir.path(), None, &["a.sql"]), Ok(()));
    assert!(make(EngineKind::Postgres, Path::new(""), None, &[]).unwrap_err().contains("choose a folder"));
    assert!(make(EngineKind::Postgres, &dir.path().join("no"), None, &[]).unwrap_err().contains("folder not found"));
    assert!(make(EngineKind::MySql, dir.path(), None, &[]).unwrap_err().contains("schema"));
    assert!(make(EngineKind::Postgres, dir.path(), None, &["../a.sql"]).unwrap_err().contains("../a.sql"));
}

#[test]
fn ddl_folders_are_the_same_target_only_with_the_same_folder_and_dialect() {
    // a = (Postgres, /a), b = a with another name: same_target
    // (Postgres, /b), (Sqlite, /a), and a server profile: not same_target, in both directions
}

#[test]
fn every_engine_runs_statements_and_a_ddl_folder_does_not() {
    for e in EngineKind::ALL {
        let (live, folder) = (e.capabilities(), Capabilities::ddl_folder(e));
        assert!(live.contains(Capabilities::RUNS_STATEMENTS), "{e:?}");
        assert!(!folder.contains(Capabilities::RUNS_STATEMENTS), "{e:?}");
        assert_eq!(folder.contains(Capabilities::SCHEMAS), live.contains(Capabilities::SCHEMAS), "{e:?}");
    }
}
```

Write the third test's assertions as its comments say. If `saveslot-core` has no `tempfile` dev-dependency, use `std::env::temp_dir()` for the existing folder.

- [ ] **Step 2:** Run `cargo test -p saveslot-core ddl_folder`. Expected: does not compile.
- [ ] **Step 3: Implement.** In `validate`, `summary` and `same_target` the `ddl` case comes before the `is_networked` one. `read_first` entries are valid when `RelPath::new` accepts them; the error names the entry.
- [ ] **Step 4:** Run `cargo test -p saveslot-core`. Expected: PASS. `cargo check --workspace --all-targets` compiles (add `ddl: None` where profiles are built field by field).
- [ ] **Step 5: Commit** `Add a profile kind for folders of DDL files`.

### Task 2: The two file formats

**Files:**
- Modify: `crates/saveslot-store/src/connections.rs`, `crates/saveslot-store/src/newer_tests.rs`, `crates/saveslot-core/src/workspace.rs`, `crates/saveslot-core/src/workspace/tests.rs`, `crates/saveslot-app/src/workspace_state.rs`, `crates/saveslot-app/src/workspace_ui_tests.rs`, `CHANGELOG.md`

**Interfaces:**
- Consumes: Task 1.
- Produces: `CONNECTIONS_VERSION = 2`; `WORKSPACE_FORMAT = 2` (the newest known) and private `BASE_FORMAT = 1` (what `WorkspaceDoc::new` writes). In memory a workspace profile's `ddl.path` is absolute; in the file it is relative.

- [ ] **Step 1: Write the failing tests.** In `workspace/tests.rs`:
  - `the_key_of_an_existing_data_source_does_not_change`: `secret_key` of a fixed PostgreSQL and a fixed SQLite profile (all ids fixed) equals two literal UUIDs. Get the literals by running the test on the code **before** this task, and paste them in.
  - `a_ddl_folders_key_follows_its_folder`: two paths give two keys; changing only `name` gives the same key.
  - `the_format_rises_only_with_a_ddl_folder`: `new` then `set_source(postgres)` has `format = 1`; `set_source(ddl)` makes it `2`; `remove_source` leaves `2`; `is_newer()` is false for 2 and true for 3; parsing alone never changes `to_text()`.
  - `a_committed_ddl_folder_stays_inside_the_workspace`: for `/etc`, `../x` and `C:\x`, `sources()` leaves the data source out and warns with its name and "outside the workspace"; `db` and `.` are kept. The same for a `read_first` entry of `../a.sql`.

  In `newer_tests.rs`: the expected `needs` of `connections.toml` becomes `"0.10.0"`, and a version 1 file (the 0.3 to 0.9 fixtures) still loads. In `workspace_ui_tests.rs`:
  - `a_shared_ddl_folder_is_saved_relative_and_known_by_its_full_path`: saving `<root>/db` writes `path = "db"`; the in-memory profile has the absolute path.
  - `a_ddl_folder_outside_the_workspace_cannot_be_shared`: saving another folder is refused and the file is unchanged.
  - `a_shared_ddl_folder_that_is_a_link_out_is_left_out` (`#[cfg(unix)]`): `db` is a symlink to a folder outside; the data source is not listed and the notice names it.
- [ ] **Step 2:** Run `cargo test -p saveslot-core workspace && cargo test -p saveslot-store newer`. Expected: FAIL.
- [ ] **Step 3: Implement.** `secret_key` appends the folder to the hashed text only when `ddl` is `Some`. `reload` joins the path to the root as it does for SQLite and uses `leads_out` for the link check. `save_source` strips the root, and refuses a path that is not under it with "A workspace data source can only use a folder inside the workspace."
- [ ] **Step 4:** Run the two commands again and `cargo test -p saveslot-app workspace_ui_tests`. Expected: PASS.
- [ ] **Step 5: Commit** `Save DDL folders in connections.toml and workspace.toml`.

### Task 3: The reader says where things are

**Files:**
- Modify: `crates/saveslot-schema/src/read_sql.rs`, `crates/saveslot-schema/src/read_sql/tests.rs`, `crates/saveslot-schema/src/lib.rs`, `crates/saveslot-app/src/schema_compare_tab.rs`, `CHANGELOG.md`

**Interfaces:**
- Produces:
  - `pub struct Place { pub file: String, pub line: u64 }` (1-based)
  - `ReadModel.places: Places`, with `Places::get(&self, id: &ObjectId, part: Option<&str>) -> Option<&Place>`. `part` is the name of an index: indexes live inside their table's body and have no `ObjectId`. A part without a statement of its own gives the object's place.
  - `read_ddl` keeps its signature but reads `files` **in the order given**; it no longer sorts.

- [ ] **Step 1: Write the failing tests:**

```rust
#[test]
fn every_object_knows_the_file_and_line_that_created_it() {
    let read = read_ddl(EngineKind::Postgres, "db", None, &[
        named("b.sql", "CREATE TABLE t (id int);\n"),
        named("a.sql", "-- views\n\nCREATE VIEW v AS\n  SELECT id FROM t;\nALTER TABLE t ADD COLUMN n int;\nCREATE INDEX t_n ON t (n);\n"),
    ]);
    assert_eq!(read.reports, []);
    assert_eq!(place(&read, "t"), ("b.sql", 1)); // read first though "a" sorts first; ALTER does not move it
    assert_eq!(place(&read, "v"), ("a.sql", 3)); // the CREATE, not the comment above it
    assert_eq!(part(&read, "t", "t_n"), ("a.sql", 6));
    assert_eq!(part(&read, "t", "id"), ("b.sql", 1)); // no statement of its own: the table's
}

#[test]
fn a_second_definition_is_reported_and_the_first_stays() {
    // a.sql: CREATE TABLE t (id int);   b.sql: "\nCREATE TABLE t (other text);"
    // one report: Unsupported, file b.sql, line 2, message contains "defined twice"
    // place(t) == ("a.sql", 1); t's only column is id
}

#[test]
fn reading_again_after_an_edit_changes_only_what_the_edit_changed() {
    // two tables in two files; add a column to the second; read both versions
    // the first table's Object is equal in both models; the second's differs only in columns
}
```

  Add the helpers `named(name, text) -> DdlFile` and `place(&ReadModel, name) -> (&str, u64)` and `part(&ReadModel, table, name)`. Write the last two as their comments say. Run the third for all of `EngineKind::ALL`, with a default schema of `"s"` for the MySQL family.
- [ ] **Step 2:** Run `cargo test -p saveslot-schema read_sql`. Expected: FAIL.
- [ ] **Step 3: Implement.** `Reader` holds the place of the statement being read, `add` records it when it creates the object, and `create_index` under the table's id and the index's name. Skip leading comments when working out the line. The compare tab sorts its files by name before calling, so its behaviour stays.
- [ ] **Step 4:** Run `cargo test -p saveslot-schema && cargo test -p saveslot-conformance --test ddl_folder_mysql`. Expected: PASS, the generator round trips included.
- [ ] **Step 5: Commit** `Record where DDL files define each object`.

### Task 4: Reading a folder

**Files:**
- Create: `crates/saveslot-store/src/ddl_folder.rs` (tests in the module)
- Modify: `crates/saveslot-store/src/lib.rs`, `crates/saveslot-app/src/schema_compare_tab.rs` (drop its `read_folder` and `MAX_FOLDER_BYTES`), `CHANGELOG.md`

**Interfaces:**
- Produces:

```rust
pub struct DdlText { pub name: String, pub text: String }        // name: path inside the folder, with `/`
pub struct UnreadFile { pub name: String, pub why: String }
pub struct DdlFolder { pub files: Vec<DdlText>, pub unread: Vec<UnreadFile> }
#[derive(thiserror::Error)] pub enum DdlFolderError { Missing(PathBuf), Unreadable(PathBuf, io::Error), TooLarge(PathBuf), Cancelled }
pub fn read_ddl_folder(root: &Path, read_first: &[String], cancel: &AtomicBool) -> Result<DdlFolder, DdlFolderError>
```

- [ ] **Step 1: Write the failing tests:**
  - `files_come_in_name_order_after_those_read_first`: files `indexes/i.sql`, `tables/b.sql`, `tables/a.sql`, `types.sql`, `z.SQL`, `notes.txt`; with `["types.sql", "tables/"]` the names are `types.sql, tables/a.sql, tables/b.sql, indexes/i.sql, z.SQL`; without, plain name order; no file appears twice when `["tables/a.sql", "tables/"]` names it twice.
  - `an_entry_to_read_first_that_does_not_exist_is_reported`: `unread` holds its name and "does not exist".
  - `a_file_that_is_not_utf8_is_reported_and_the_rest_is_read`.
  - `a_byte_order_mark_is_not_part_of_the_text`: `"\u{feff}CREATE TABLE t (id int);\r\nCREATE TABLE u (id int);"` comes back without the mark; `read_ddl` on it (test in `schema_compare_ui_tests.rs`, where both crates are at hand) reports nothing and puts `u` on line 2.
  - `an_empty_folder_reads_as_nothing` (`Ok`, no files), `a_missing_folder_is_an_error`, `links_are_not_followed` (`#[cfg(unix)]`, a link named in `read_first` included), `the_git_folder_is_left_out` (`.git/x.sql`; other hidden folders are read, as compare does today).
  - `an_entry_to_read_first_that_leads_out_is_not_read`: `../secret.sql` and an absolute path land in `unread` with "outside the folder". A hand-edited `connections.toml` is not validated on load, so the reader checks too.
  - `more_than_the_limit_is_refused`: use a private `read_within(root, read_first, cancel, limit)` with a limit of 10 bytes.
- [ ] **Step 2:** Run `cargo test -p saveslot-store ddl_folder`. Expected: does not compile.
- [ ] **Step 3: Implement**, moving the walk from the compare tab. The tab keeps its own message for a folder without `.sql` files, and adds each `UnreadFile` to its reports.
- [ ] **Step 4:** Run `cargo test -p saveslot-store && cargo test -p saveslot-app schema_compare`. Expected: PASS.
- [ ] **Step 5: Commit** `Read DDL folders in one place, and past a bad file`.

### Task 5: A session with no server

**Files:**
- Create: `crates/saveslot-pg/src/session/ddl.rs`
- Modify: `crates/saveslot-pg/src/session.rs` (`connect_untracked`, `Canceller`, the handle), `introspect.rs`, `model.rs`, `describe.rs`, `session/mysql.rs` (`is_mysql_family`), `CHANGELOG.md`
- Test: `crates/saveslot-pg/src/session/ddl.rs`

**Interfaces:**
- Consumes: `ConnectionProfile.ddl`, `Capabilities::ddl_folder`, `nothing_runs_here`.
- Produces:
  - `SessionHandle::connect` on a profile with `ddl` checks that the folder exists and returns a handle with no network use. `info()`: `engine` = dialect, `capabilities = Capabilities::ddl_folder(dialect)`, `current_database = profile.database`, `read_only = true`, `server_version` empty, `mysql: None`.
  - `SessionHandle::set_structure(&self, model: Arc<DatabaseModel>)`: all clones see it. Does nothing on other sessions.
- Answered from the structure: `tree_database`, `node_database`, `list_databases` (one), `list_schemas`, `list_relations`, `introspect_schema`, `read_table_form_schema`, `read_create_details` (nothing to add), `object_source`, `table_ddl` (as `TableDdl::Model`). `ping` answers zero.

- [ ] **Step 1: Write the failing tests**, each over `EngineKind::ALL`:
  - `structure_is_answered_from_the_model`: a model with schemas `a` and `b` and a table in `a`; `list_databases` is one entry named after the profile's database (for MySQL too, not the server node); `list_schemas` is `a, b`; `introspect_schema("a", ..)` equals the model's schema; an unknown schema is an error; after a second `set_structure` through a clone, the first handle sees the new model.
  - `everything_that_would_run_is_refused`: `query`, `query_timeout`, `query_params`, `execute`, `execute_bound`, `apply`, `run_schema`, `stream`, `load`, `describe_table`, `estimate_rows` and `relation_stats` each return an error whose text contains `Shop schema is a folder of DDL files, so nothing runs here.` For `execute` it is `StatementOutcome::Error` with SQLSTATE `0A000`; for `stream`, the first event is `Failed`. `tx_status` stays `Idle`.
  - `cancel_and_close_return_at_once`: `cancel_until_idle` with a 5 s limit returns within 1 s; `close` ends the state watch.
  - `a_missing_folder_does_not_connect`.
- [ ] **Step 2:** Run `cargo test -p saveslot-pg ddl`. Expected: does not compile.
- [ ] **Step 3: Implement.** An actor like `fake`'s that refuses each command, listing every `Command` variant (no `_` arm), so a command added later does not compile until someone decides. The model sits in the handle behind an `Arc<RwLock<..>>`. `is_sqlite` and `is_mysql_family` are false for this session, so any read without an answer of its own falls through to a refused query.
- [ ] **Step 4:** Run `cargo test -p saveslot-pg` and `./scripts/check-deps.sh`. Expected: PASS.
- [ ] **Step 5: Commit** `Add a session that knows structure and runs nothing`.

### Task 6: Opening a folder

**Files:**
- Create: `crates/saveslot-app/src/profile_connections/ddl.rs`, `crates/saveslot-app/src/ddl_folder_ui_tests.rs`
- Modify: `crates/saveslot-app/src/profile_connections.rs`, `profile_connections/model.rs` (`load_model_as`), `main.rs`, `connection_manager/list.rs`, `connection_manager/details.rs`, `locales/en-US.ftl`, `CHANGELOG.md`

**Interfaces:**
- Consumes: Tasks 1, 3, 4, 5.
- Produces:
  - `pub struct DdlState { pub root: PathBuf, pub reports: Vec<Report>, places: Places, .. }` as `ProfileConnections.ddl: Option<DdlState>`; unread files are `Report`s of kind `Unsupported` at line 1
  - `ProfileConnections::unread_count(&self) -> usize` (`Unsupported` only)
  - `ProfileConnections::place_of(&self, id: &ObjectId, part: Option<&str>) -> Option<(PathBuf, u64)>`
  - `ProfileConnections::database_label(&self, database: &str) -> String`: the profile's name for a DDL folder, else `database`. The explorer, the database choice and the status bar show it; everything stored keeps the database name.
  - `pub(crate) fn read_source(p: &ConnectionProfile, cancel: &AtomicBool) -> Result<ReadModel, String>` in `ddl.rs`: folder, order, dialect and schema; for a background thread. Used by Tasks 7 and 11 too.
  - test helper `open_folder(cx, files: &[(&str, &str)], dialect) -> (Connected, TempDir)`

- [ ] **Step 1: Write the failing UI tests:**
  - `a_folder_opens_and_its_tables_are_in_the_explorer`: `tables/t.sql` and `views/v.sql`; the explorer shows database `Shop schema`, schema `public`, `t` and `v`; `saveslot.db` holds no cached model for the profile.
  - `a_change_on_disk_is_followed_and_the_tree_stays_as_it_was`: with `t` expanded and selected, write a new file; its table appears, `t` stays expanded and selected.
  - `rewriting_a_file_with_the_same_text_changes_nothing`: the `Arc` of the model is the same one afterwards.
  - `a_subfolder_moved_in_or_out_is_noticed`: rename a folder of files from outside into the root, then back.
  - `an_empty_folder_opens_and_says_so`: the window opens; the explorer shows "No objects in these files".
  - `a_folder_that_goes_away_keeps_its_last_structure`: delete it; objects stay and a notice names the folder; recreate it and **Refresh**; the new structure shows.
  - `closing_the_window_stops_the_reading`: disconnect while a read is held; its cancel flag is set and the watcher is gone.
- [ ] **Step 2:** Run `cargo test -p saveslot-app ddl_folder_ui_tests`. Expected: does not compile.
- [ ] **Step 3: Implement.** `load_model_as` turns to `ddl.rs` when the capability is missing and skips the cache, levels and pipeline. After a read: if the model equals the current one, update only reports and places; else `set_structure`, then `set_model`. Watch with `Watcher::start(&[root])` off the UI thread, before the first read, and drain every 500 ms as `workspace_state/index.rs` does; any path outside `.git` triggers a read. A read that is running when a change arrives is followed by one more. Pass `Watcher::fallback` on as a `ProfileEvent::Notice`. The timed refresh and latency check skip this profile. The connection list shows the dialect's icon, "DDL folder" and the path.
- [ ] **Step 4:** Run the tests three times. Expected: PASS each time.
- [ ] **Step 5: Commit** `Open a folder of DDL files in the main window`.

### Task 7: The connection form

**Files:**
- Modify: `crates/saveslot-app/src/form_model.rs`, `connection_form.rs`, `connection_manager.rs` (`run_test`), `ddl_folder_ui_tests.rs`, `locales/en-US.ftl`, `CHANGELOG.md`

**Interfaces:**
- Consumes: Task 1, `read_source`.
- Produces: `FormValues.ddl: Option<DdlForm>` with `pub struct DdlForm { pub path: String, pub dialect: EngineKind, pub schema: String, pub read_first: String }` (one entry per line); `FormLayout::for_ddl_folder() -> FormLayout` and `FormLayout.ddl_fields: bool`.

- [ ] **Step 1: Write the failing tests.** In `form_model.rs`:
  - `a_ddl_folder_goes_through_the_form_unchanged`: `from_profile` then `to_profile` gives the same profile, blank lines in `read_first` dropped.
  - `an_unnamed_ddl_folder_is_named_after_the_folder`.
  - `renaming_a_ddl_folder_keeps_its_database_name`: rename `Shop schema` to `Shop`; `name` changes, `database` stays `Shop schema`.
  - `a_ddl_folder_has_no_server_fields`: no server, file, socket or session fields and no timeouts.

  In `ddl_folder_ui_tests.rs`:
  - `the_form_adds_a_ddl_folder`: choose the type; only the Connection tab is left; fill in, save; the profile is in the list and in `connections.toml`.
  - `a_renamed_ddl_folder_shows_its_new_name`: rename, open; the explorer and the refusal text say the new name.
  - `changing_the_dialect_changes_the_suggested_schema`: PostgreSQL `public`, SQLite `main`, MySQL empty; a schema typed by hand stays.
  - `testing_a_ddl_folder_says_what_it_found`: one table, one view and one `CREATE AGGREGATE` give "2 objects in 1 schema, 1 statement not read".
- [ ] **Step 2:** Run `cargo test -p saveslot-app form_model && cargo test -p saveslot-app ddl_folder_ui_tests`. Expected: FAIL.
- [ ] **Step 3: Implement.** A fourth segment in `type_switch`, labels from the spec (**DDL folder**, **Folder**, **Dialect**, **Schema** with "for names written without one", **Read first**). **Choose…** picks a directory. `run_test` counts through `read_source` on a background thread instead of connecting. Plurals go through the `.ftl` file.
- [ ] **Step 4:** Run both again. Expected: PASS.
- [ ] **Step 5: Commit** `Add DDL folders from the connection form`.

### Task 8: Opening an object opens its file

**Files:**
- Modify: `crates/saveslot-app/src/sidebar.rs` (`activate`), `main_window.rs` (`open_relation`, `go_to_object`, `open_source`, `open_routine`), `source_tab.rs` (`fetch_source`), `ddl_folder_ui_tests.rs`, `CHANGELOG.md`

**Interfaces:**
- Consumes: `place_of`; `source_tab::line_start`.
- Produces: `MainWindow::open_file_line(&mut self, path: PathBuf, line: u64, window, cx)`; private `open_place(&mut self, database: &str, schema: &str, name: &str, kind: ObjectKind, part: Option<&str>, window, cx) -> bool`, true when it handled the request.

- [ ] **Step 1: Write the failing UI tests:**
  - `a_double_click_goes_to_the_statement_that_created_the_object`: a table on line 5 of `tables/t.sql`; one file tab, caret on line 5; again: still one tab. The same for a view and a function.
  - `parts_of_a_table_go_to_the_table`: activating a column, an index made in its own statement and an inline constraint: the index goes to its `CREATE INDEX`, the others to the table. Today activating these rows does nothing or folds them, so `SchemaSidebar::activate` emits `SidebarEvent::OpenPlace { object: ObjectRef, part: Option<String> }` for them when the session lacks `RUNS_STATEMENTS`.
  - `search_and_go_to_definition_go_to_the_file_too`: a `Target::Object` choice, and go to definition on `t` in a console.
  - `the_ddl_files_complete_against_the_folder`: in the file just opened, completion after `SELECT * FROM ` offers the tables of the other files.
  - `copy_ddl_works_without_a_server`: the clipboard holds `CREATE TABLE` with the columns.
  - `a_file_edited_since_it_was_read_still_opens`: truncate the file, then activate; the caret is at the end, no panic.
- [ ] **Step 2:** Run `cargo test -p saveslot-app ddl_folder_ui_tests`. Expected: FAIL.
- [ ] **Step 3: Implement.** The four functions ask `open_place` first when the session lacks `RUNS_STATEMENTS`. `open_file_line` works out the offset after the text is read. `fetch_source` writes a relation's DDL from the model with `saveslot_schema::ddl_text`.
- [ ] **Step 4:** Run again. Expected: PASS.
- [ ] **Step 5: Commit** `Go to the file and line that define an object`.

### Task 9: Hide what needs a server

**Files:**
- Modify: `crates/saveslot-app/src/keymap.rs`, `sidebar.rs`, `palette.rs`, `main_window.rs`, `main_window/status_bar.rs`, `query_tab.rs`, `query_tab/file.rs`, `generate_tab.rs`, `services.rs`, `settings_ui_tests.rs`, `ddl_folder_ui_tests.rs`, `locales/en-US.ftl`, `CHANGELOG.md`

**Interfaces:**
- Produces:
  - `keymap::NEEDS_SERVER: &[&str]`, `keymap::WORKS_WITHOUT_SERVER: &[&str]`, `keymap::needs_server(action: &str) -> bool`
  - `SidebarEvent::needs_server(&self) -> bool`, a `match` without a `_` arm
  - `sidebar::ddl_menu_items(kind: MenuKind) -> &'static [(&'static str, &'static str)]` (label, action)

  `NEEDS_SERVER` is every data grid and cell action, everything that runs, explains, commits, rolls back or sets a transaction, `Reconnect`, and of the explorer's actions: `OpenData`, `OpenStructure`, `SelectStarQuery`, `ExportRelation`, `ExportSchemaTables`, `ImportIntoTable`, `ImportIntoNewTable`, `CopyRelationTo`, `CopySchemaTablesTo`, `DumpDatabase`, `DumpSchema`, `RestoreDatabase`, `RunSqlScript`, `SearchData`, `GenerateTestData`, `MaintenanceDialog`, `EditGrants`, `CockroachJobDialog`, `EditComment`, `DropObject`, `ModifyTable`, `ModifyObject`, `EditSource`, every `New…` that makes a database object, `ManageRoles`, `OpenInfo`, `ReadSchemaNames`, `ReadSchemaStructure`, `ReadSchemaSources`, `ResetSchemaLevel`. The rest work without one.

- [ ] **Step 1: Write the failing tests.** In `settings_ui_tests.rs`, `every_action_says_whether_it_needs_a_server`: over `cx.all_action_names()` with the `saveslot::` prefix, each is in exactly one of the two lists, and neither list names an action that does not exist. In `ddl_folder_ui_tests.rs`:
  - `no_menu_offers_what_needs_a_server`: no `ddl_menu_items` entry of any `MenuKind` satisfies `needs_server`; schema menus have Compare schema, Show diagram, Generate SQL, Save model snapshot and Refresh.
  - `find_action_lists_only_what_works`: nothing from `NEEDS_SERVER` in a folder's window; all of it in a SQLite one.
  - `an_action_that_needs_a_server_does_nothing`: dispatch each of `NEEDS_SERVER` with the explorer, then the editor, focused; no dialog opens and the number of tabs stays.
  - `a_console_has_no_run_and_says_why_when_asked`: Run, Explain and transaction controls are not drawn; `run(RunScope::All)` gives the notice with the refusal text; no session is opened.
  - `a_mapped_script_completes_and_does_not_run`: in a workspace, a file mapped to the folder with schema `public`; completion after `SELECT * FROM ` offers `t`, an unknown table is an error, Run is refused and no `SET search_path` is sent. Opened while a SQLite data source is connected, the same file shows the banner with **Switch to Shop schema**, and pressing it opens the folder.
  - `the_status_bar_names_the_folder_and_its_dialect`: "DDL folder · PostgreSQL", no latency, no session count.
  - `diagram_generator_and_dependencies_open`: each opens a tab without an error. The generator still offers owners and comments for PostgreSQL.
- [ ] **Step 2:** Run `cargo test -p saveslot-app needs_a_server && cargo test -p saveslot-app ddl_folder_ui_tests`. Expected: FAIL.
- [ ] **Step 3: Implement.** Three gates over the session's own refusal: menus and Find Action list only what works; the main window refuses a `SidebarEvent` that `needs_server`; `QueryTab::refuse_elsewhere` refuses first when `RUNS_STATEMENTS` is missing, and every path that runs or opens a session passes through it. "Rename in database" in Find usages is hidden too. `generate_tab` takes its options from `info.engine.capabilities()`.
- [ ] **Step 4:** Run again, then `cargo test -p saveslot-app` and `./scripts/check-deps.sh`. Expected: PASS.
- [ ] **Step 5: Commit** `Hide what a DDL folder cannot do`.

### Task 10: The Problems tab

**Files:**
- Create: `crates/saveslot-app/src/ddl_problems_tab.rs`
- Modify: `crates/saveslot-app/src/main_window.rs` (`TabView::Problems`, tab icon, `tab_infos`), `main_window/status_bar.rs`, `main.rs`, `ddl_folder_ui_tests.rs`, `locales/en-US.ftl`, `CHANGELOG.md`

**Interfaces:**
- Consumes: `DdlState.reports`, `unread_count`, `open_file_line`.
- Produces: `DdlProblemsTab::new(conns: Entity<ProfileConnections>, cx) -> Self`; `ProblemsEvent::Open { path: PathBuf, line: u64 }`; `MainWindow::open_problems(&mut self, window, cx)` (one tab at most).

- [ ] **Step 1: Write the failing UI tests:**
  - `what_was_not_read_is_listed_with_its_place`: `CREATE AGGREGATE` on line 3 of `a.sql`, an `INSERT`, and a file that is not UTF-8. The status bar says "2 not read"; clicking it opens the tab with two rows (file, line, reason, start of the statement); "Show skipped" adds the `INSERT`; clicking the first row opens `a.sql` at line 3.
  - `problems_follow_the_files`: correct the file on disk; the row and the count go away while the tab is open.
  - `a_problem_without_a_place_does_not_open_anything`: a foreign key to a table no file defines has no file; its row shows the reason and a click does nothing.
  - `with_nothing_wrong_the_status_bar_shows_no_count`.
- [ ] **Step 2:** Run `cargo test -p saveslot-app ddl_folder_ui_tests`. Expected: does not compile.
- [ ] **Step 3: Implement.** Rows use `uniform_list`: a large dump can hold thousands of skipped statements.
- [ ] **Step 4:** Run again. Expected: PASS.
- [ ] **Step 5: Commit** `List what could not be read from a DDL folder`.

### Task 11: Compare with a saved folder

**Files:**
- Modify: `crates/saveslot-app/src/schema_compare_tab.rs`, `schema_compare_ui_tests.rs`, `ddl_folder_ui_tests.rs`, `locales/en-US.ftl`, `CHANGELOG.md`

**Interfaces:**
- Consumes: `read_source`; `Store::load_connections`; `workspace_state::current(cx)`, `WorkspaceState::sources`.
- Produces: `Kind::Source`, `Wanted::Source(Box<ConnectionProfile>)`; test accessor `set_source_for_test(side: usize, profile: &ConnectionProfile, cx)`.

- [ ] **Step 1: Write the failing tests:**
  - `a_saved_ddl_folder_migrates_a_database_and_then_they_are_equal`, in `schema_compare_ui_tests.rs`, over `SAVESLOT_TEST_PG_URL`, `SAVESLOT_TEST_CRDB_URL`, `SAVESLOT_TEST_MYSQL_URL`, `SAVESLOT_TEST_MARIADB_URL` and a temporary SQLite file. The folder holds a parent and child table with a foreign key and an index, split over `tables/` and `indexes/` and read with `read_first = ["tables/"]`. The database starts without the index and with one extra column. Compare; tick everything; run the script; compare again: no differences. Then swap direction: the script changes the folder's side and **Open in console** is not offered. Use schema `phase17_ddl` and drop it before and after.
  - `the_choice_lists_saved_folders_of_this_computer_and_of_the_workspace`: both are listed, server connections are not.
  - `a_saved_folder_keeps_its_own_dialect`: a SQLite folder against a PostgreSQL schema gives today's message about engines that cannot be compared.
  - `what_a_saved_folder_could_not_read_is_listed_above_the_result`.
  - In `ddl_folder_ui_tests.rs`, `a_folder_is_compared_with_its_snapshot_from_its_own_window`: save a snapshot, add a column on disk, compare: one difference; no **Open in console**.
- [ ] **Step 2:** Run `cargo test -p saveslot-app compare`. Expected: FAIL.
- [ ] **Step 3: Implement.** The new side is labelled **DDL source** and loads like a snapshot: own engine, `database: None`, only the other side's schema kept, and the existing refusal when the files define nothing in it. When the session lacks `RUNS_STATEMENTS`, a **Database** side also has `database: None` and takes its capabilities from `engine.capabilities()`: the script is for a real database of that dialect. Connections are read off the UI thread, as `copy_dialog.rs` does.
- [ ] **Step 4:** Run again with the test servers up (at most three at a time). Expected: PASS, and no `SKIP` lines for servers that are running.
- [ ] **Step 5: Commit** `Compare a database with a saved DDL folder`.

### Task 12: Documentation and the full check

**Files:**
- Create: `docs/decisions/ADR-097-ddl-folder-data-sources.md`
- Modify: `docs/user/schema-tools.md`, `docs/user/workspaces.md`, `docs/user/connections.md`, `CONTEXT.md`, `CLAUDE.md` (next free ADR: ADR-098), `CHANGELOG.md`

- [ ] **Step 1: Write ADR-097.** Decisions: the session without a server and why the session was not made optional; one capability; the profile format and both version rules, with the price for someone going back to 0.9; the stable database name; the path rule for committed files; no cached model; places kept beside the model, not in it. If ADR-097 is taken by then, use the next free number throughout.
- [ ] **Step 2: Write the user docs.** `connections.md`: adding a folder, dialect, schema, read first. `schema-tools.md`: browsing, problems, **DDL source** in compare, what is not read. `workspaces.md`: sharing a folder, mapping files to it, that they complete and never run. `CONTEXT.md`, under Connections: "**DDL folder**: a data source that is a folder of `.sql` files. It has structure and no server, so nothing runs on it."
- [ ] **Step 3: Gather the changelog.** One user-visible entry under **Added** covers the feature; the rest is under **Internal**.
- [ ] **Step 4: Run everything:**

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
./scripts/check-deps.sh
```

Expected: all pass. Run `cargo test -p saveslot-app ddl_folder_ui_tests` three more times.
- [ ] **Step 5: Look at it in a real window**, light and dark: the form, the explorer, a problem, a compare. Note in the report anything that was not seen.
- [ ] **Step 6: Commit** `Document DDL folder data sources`. Leave the checkboxes in the phase document to the owner.
