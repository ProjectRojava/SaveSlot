# v0.9 workspaces, local history, index and Git Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Implement Phase 17 subphases 17b (workspaces and files), 17d (local history), 17c (index, search, usages, bookmarks) and 17e (read-only Git).

**Architecture:** The format, secret check, mapping inheritance, symbol extraction and line changes are pure code (`saveslot-core`, `saveslot-lang`). File access, the watcher, the index, history and Git live in `saveslot-store`, run off the UI thread and are polled from GPUI tasks. `saveslot-app` adds the Files window, file-backed consoles, the new Search Everywhere tabs and the history and bookmark windows.

**Tech Stack:** `toml_edit` (keeps unknown keys), `notify =9.0.0` (already in `Cargo.lock`), `gix =0.90.0` (already downloaded), `sha2` (already in `Cargo.lock`), `trash =5.4.2` (**needs the owner's yes**).

**Spec:** `docs/phases/v0.9/phase-17b…17e-*.md` and `docs/decisions/ADR-085-workspaces.md`. Read both.

**Order:** 17b → 17d → 17c → 17e. 17c's workspace-wide rename needs 17d's labelled snapshots.

## Global Constraints

- Everything in CLAUDE.md. In particular: no `unwrap`/`expect`/panics on user, server or file data; no `#[allow(dead_code)]`; test-only helpers `#[cfg(test)]`; no blocking calls on the GPUI main thread; `saveslot-app` never depends on tokio; no `EngineKind::` outside the files `check-deps.sh` allows.
- **No commits and no pushes** unless the owner asks. Never run `git checkout`, `git restore`, `git stash` or anything else that discards work.
- Nothing is downloaded or installed without the owner's yes.
- A workspace is data: opening one connects to nothing and runs nothing (ADR-085).
- No password, secret or token is ever written under `.saveslot/`, to `saveslot.db` history, or to a log.
- SaveSlot **never writes under `.git`**; repositories are **always opened with reduced trust** (ADR-085).
- Without a workspace open, SaveSlot behaves exactly as before.
- Every task that changes behaviour adds its line to `CHANGELOG.md` under `## [Unreleased]`.
- Bounds: files read at most 8 MiB and UTF-8 only; at most 20,000 files and 32 folders deep in the tree and index.
- Git status budget on 10,000 files: 100 ms warm, 500 ms re-hashed.
- History defaults: a snapshot every 5 minutes of editing, kept 30 days, at most 200 MiB; labelled snapshots are never pruned.
- Test env: `set -a; . .superpowers/sdd/test-env.sh; set +a` (never echo the values). Final verification is one full run, about 10 minutes.

## Rulings made while planning (owner may overturn)

1. **Files live in the main window**, so a file is edited after connecting to a data source. The start screen only opens and closes workspaces.
2. **A file mapped to another data source than the connected one does not run.** The toolbar says which one it wants and offers to switch. Database and schema mappings rebind in place.
3. **Workspace data sources** are created in the connection form with a *Save in: This computer / This workspace* choice.
4. **Deleting to the trash** goes through one function, `saveslot_store::files::move_to_trash`, so `trash` (marked unmaintained, 5.4.2 final) can be replaced in one place.
5. **Bookmarks in the editor margin are coloured bars**, not digit glyphs; the digit or letter shows in the Bookmarks window.
6. **The file index is `.saveslot/local/index.json`**, a cache: every entry is checked against the file's size and time before use.

## Review Focus

Each has a test in the task named.

1. A workspace from a stranger reuses the id of one of your own connections: yours is untouched and its password is never sent to the workspace's host. (Task 5)
2. A file with CRLF line endings or a byte-order mark is saved back the same way; a non-UTF-8 file is refused, never rewritten lossily. (Task 6)
3. A file deleted or renamed outside SaveSlot while its tab has unsaved changes keeps the text and asks before recreating it. (Task 8)
4. A file mapped to production is not run against the connection you happen to be on. (Task 9)
5. The workspace folder is a subfolder of a larger Git repository: statuses and markers still match. (Task 18)

---

## 17b: workspaces and files

### Task 1: Rename the main window

**Files:**
- Rename: `crates/saveslot-app/src/workspace.rs` → `main_window.rs`, `workspace/` → `main_window/`
- Modify: `main.rs`, `app_view.rs`, `keymap.rs`, `actions.rs` and every `crate::workspace` user

**Produces:** `MainWindow`, `MainTab`, `MainWindowEvent`, `Screen::Main`, `AppView::open_main_window(_in)`, `AppView::close_main_window`, `CTX_MAIN_WINDOW = "MainWindow"`.

- [ ] **Step 1:** `git mv`, then rename `Workspace`, `WorkspaceTab`, `WorkspaceEvent`, `CTX_WORKSPACE` and the `open_workspace*`/`close_workspace` methods. Mechanical only.
- [ ] **Step 2:** Run `cargo test -p saveslot-app` and `cargo clippy --workspace --all-targets -- -D warnings`. Expected: same results as before the rename.
- [ ] **Step 3:** `grep -rnE "\bWorkspace(Tab|Event)?\b|CTX_WORKSPACE" crates/saveslot-app/src` — only the model and diagram words that are not this window may remain.

### Task 2: The workspace format

**Files:**
- Create: `crates/saveslot-core/src/workspace.rs`
- Modify: `crates/saveslot-core/src/lib.rs`, `crates/saveslot-core/Cargo.toml` (`toml_edit.workspace = true`, `serde` already present)

**Produces:**

```rust
pub const WORKSPACE_FORMAT: i64 = 1;
pub struct FormatError { pub line: Option<usize>, pub message: String }
pub struct RelPath(String);              // `/`-separated, inside the folder
impl RelPath { pub fn new(s: &str) -> Option<Self>; pub fn as_str(&self) -> &str; pub fn parent(&self) -> Option<RelPath>; }
pub struct Mapping { pub source: Option<Uuid>, pub database: Option<String>, pub schema: Option<String> }
pub fn resolve_mapping(all: &BTreeMap<RelPath, Mapping>, path: &RelPath) -> Mapping;
pub struct WorkspaceDoc { /* toml_edit::DocumentMut */ }
impl WorkspaceDoc {
    pub fn new(id: Uuid) -> Self;
    pub fn parse(text: &str) -> Result<Self, FormatError>;
    pub fn id(&self) -> Uuid;
    pub fn is_newer(&self) -> bool;      // format > 1: read, never written
    pub fn sources(&self) -> (Vec<ConnectionProfile>, Vec<String>); // sanitised, with warnings
    pub fn set_source(&mut self, p: &ConnectionProfile);
    pub fn remove_source(&mut self, id: Uuid);
    pub fn mappings(&self) -> BTreeMap<RelPath, Mapping>;
    pub fn set_mapping(&mut self, path: &RelPath, m: Option<Mapping>);
    pub fn to_text(&self) -> String;
}
```

- [ ] **Step 1:** Write tests: `a_workspace_round_trips_and_keeps_keys_it_does_not_know`, `a_newer_format_is_read_and_marked_newer`, `a_broken_file_reports_its_line`, `a_mapping_path_may_not_leave_the_folder` (`..`, `/etc`, `C:\x`, `a/../../b` → `None`; `a\b.sql` → `a/b.sql`), `a_mapping_is_inherited_field_by_field` (folder sets source and database, file sets schema → all three), `a_data_source_loses_what_a_committed_file_may_not_say` (startup script, extra `SET`s, `auth_source = command|env|pgpass|mycnf` → keychain, each with a warning naming the source).
- [ ] **Step 2:** Run `cargo test -p saveslot-core workspace`. Expected: FAIL to compile.
- [ ] **Step 3:** Implement. Sources are `[[data_source]]` tables using `ConnectionProfile`'s serde form; mappings are `[mapping."path"]`.
- [ ] **Step 4:** Tests pass.

### Task 3: The secret check

**Files:** Create `crates/saveslot-core/src/workspace/secrets.rs`

**Produces:** `pub struct SecretFound { pub key: String, pub what: &'static str }` and `pub fn check_secrets(name: &str, text: &str) -> Result<(), SecretFound>`.

- [ ] **Step 1:** Write `a_corpus_of_secrets_is_refused` and `ordinary_workspace_text_is_allowed`. Refused: keys containing `password`, `passwd`, `secret`, `token`, `api_key`, `private_key` (any depth, unknown keys included); `scheme://user:pw@host` in any value or line; `-----BEGIN … PRIVATE KEY-----`; `AKIA` + 16 upper-case or digits. Allowed: `auth_source = { kind = "keychain" }`, `auth = "password"`, `tls.client_key = "certs/client.key"` (a path), `user = "postgres"`, `postgres://user@host/db`, SQL templates that mention a `password` column.
- [ ] **Step 2:** Run; expected FAIL.
- [ ] **Step 3:** Implement: `.toml` names are parsed and walked key by key; other files get the URL, PEM and access-key checks only.
- [ ] **Step 4:** Tests pass.

### Task 4: Reading and writing `.saveslot/`

**Files:**
- Create: `crates/saveslot-store/src/workspace.rs`
- Modify: `crates/saveslot-store/src/lib.rs` (`recent_workspaces: Vec<PathBuf>` on `AppStateFile`, max 10)

**Consumes:** `WorkspaceDoc`, `check_secrets`.
**Produces:**

```rust
pub struct OpenWorkspace { pub root: PathBuf, pub doc: WorkspaceDoc, pub problem: Option<String> }
pub fn open_workspace(root: &Path) -> Result<OpenWorkspace, WorkspaceError>;
impl OpenWorkspace {
    pub fn write(&self, name: &str, text: &str) -> Result<(), WorkspaceError>; // under .saveslot/
    pub fn save(&self) -> Result<(), WorkspaceError>;                          // workspace.toml
}
pub enum WorkspaceError { NotAFolder, Secret { file: String, key: String, what: &'static str }, Newer { file: String }, Unreadable { file: String, line: Option<usize> }, Outside(PathBuf), Io(..) }
pub struct WorkspaceUser { pub attached: Vec<PathBuf>, pub password_sources: BTreeMap<Uuid, AuthSource>, pub color: BTreeMap<Uuid, EnvTag>, pub open_files: Vec<String> }
pub fn load_workspace_user(config: &Path, id: Uuid) -> WorkspaceUser;   // <config>/workspaces.toml
pub fn save_workspace_user(config: &Path, id: Uuid, u: &WorkspaceUser) -> Result<(), StoreError>;
```

- [ ] **Step 1:** Tests: `opening_a_folder_writes_nothing`, `the_first_write_adds_a_gitignore_for_local`, `a_refused_write_names_the_key_and_leaves_the_old_file`, `an_unreadable_file_stays_where_it_is` (merge-conflict text: opened with a problem, `save` returns `Unreadable`, bytes unchanged, no sibling file), `a_symlink_out_of_the_folder_is_not_written_through` (unix), `recent_workspaces_keeps_ten_newest_first`.
- [ ] **Step 2:** Run `cargo test -p saveslot-store workspace`; FAIL.
- [ ] **Step 3:** Implement with `atomic_write`.
- [ ] **Step 4:** Pass.

### Task 5: Workspaces and their data sources in the app

**Files:**
- Create: `crates/saveslot-app/src/workspace_state.rs`, `crates/saveslot-app/src/workspace_ui_tests.rs`
- Modify: `state.rs`, `app_view.rs`, `connection_manager.rs`, `connection_manager/list.rs`, `connection_form.rs`, `connect.rs`, `actions.rs`, `keymap.rs`, `palette.rs` (actions list)

**Produces:** `WorkspaceState { open: OpenWorkspace, user: WorkspaceUser }` held as `AppState::workspace: Option<Entity<WorkspaceState>>`; `WorkspaceState::sources()`; actions `OpenFolder`, `CloseWorkspace`; `AppState::secret_for` uses

```rust
// saveslot-core::workspace
pub fn secret_key(workspace: Uuid, p: &ConnectionProfile) -> Uuid; // v5 of source id, engine, host, port, socket, database, user, proxy, TLS mode
```

- [ ] **Step 1:** Core tests: `the_stored_password_is_bound_to_the_target` (changing each of those fields changes the key; renaming the source does not).
- [ ] **Step 2:** UI tests: `opening_a_folder_lists_its_data_sources_with_a_workspace_badge`, `a_workspace_source_with_the_id_of_yours_does_not_replace_it_or_get_its_password`, `a_workspace_source_asks_for_the_password_the_first_time`, `closing_the_workspace_returns_to_your_own_connections`, `a_tag_you_set_is_not_cleared_by_the_workspace`.
- [ ] **Step 3:** Run; FAIL.
- [ ] **Step 4:** Implement: folder picker (`cx.prompt_for_paths`, directories only), recent workspaces on the start screen, "Workspace" badge on rows, form choice from ruling 3. Global and workspace sources are two lists shown together; nothing merges by id.
- [ ] **Step 5:** Pass.

### Task 6: File operations

**Files:**
- Create: `crates/saveslot-store/src/files.rs`
- Modify: `crates/saveslot-store/Cargo.toml` (`trash = "=5.4.2"`), `Cargo.toml`

**Produces:**

```rust
pub struct FileStamp { pub len: u64, pub modified: Option<SystemTime>, pub hash: [u8; 32] }
pub struct TextFile { pub text: String, pub stamp: FileStamp, pub crlf: bool, pub bom: bool } // text is LF, no BOM
pub fn read_text(path: &Path) -> Result<TextFile, FileError>;                    // NotUtf8, TooLarge
pub fn save_text(path: &Path, f: &TextFile, expect: Option<&FileStamp>) -> Result<FileStamp, FileError>; // Changed, Missing
pub struct DirEntry { pub name: String, pub path: PathBuf, pub dir: bool }
pub fn list_dir(dir: &Path) -> Result<Vec<DirEntry>, FileError>;                 // folders first; no hidden
pub fn create_file(path: &Path) -> Result<(), FileError>;                        // never overwrites
pub fn create_dir(path: &Path) -> Result<(), FileError>;
pub fn rename(from: &Path, to: &Path) -> Result<(), FileError>;                  // never overwrites
pub fn move_to_trash(path: &Path) -> Result<(), FileError>;
pub fn scratch_dir(config: &Path) -> PathBuf;
```

- [ ] **Step 1:** Tests: `crlf_and_a_byte_order_mark_are_kept`, `a_file_that_is_not_utf8_is_refused_and_untouched`, `saving_over_a_changed_file_is_refused` (same length, different bytes counts), `saving_a_deleted_file_says_missing`, `create_and_rename_never_overwrite`, `saving_keeps_permissions`. Trash is tested with `XDG_DATA_HOME` pointed at a temp folder on Linux.
- [ ] **Step 2:** FAIL. **Step 3:** Implement. **Step 4:** Pass.

### Task 7: The Files window

**Files:**
- Create: `crates/saveslot-app/src/files_panel.rs`, `files_ui_tests.rs`
- Modify: `main_window.rs` (side panel switches *Explorer | Files*), `actions.rs`, `keymap.rs`, `assets.rs`

**Consumes:** `files.rs`, `WorkspaceState`.
**Produces:** `FilesPanel`, `FilesEvent { Open(PathBuf), Moved { from, to }, Removed(PathBuf) }`, action `ToggleFiles`.

- [ ] **Step 1:** UI tests: `the_files_window_shows_folders_first_and_scratches`, `create_rename_and_move_change_the_disk`, `delete_goes_to_the_trash_after_confirming`, `deleting_a_file_with_unsaved_changes_says_so`, `an_attached_folder_is_listed_and_remembered_per_user`, `without_a_workspace_only_scratches_are_listed`.
- [ ] **Step 2:** FAIL. **Step 3:** Implement: lazy tree (a folder is listed when expanded, off the UI thread), context menu (new file, new folder, rename, move to trash, reveal with `cx.reveal_path`), drag and drop between folders, *Attach folder…*, *New scratch*. **Step 4:** Pass.

### Task 8: Editing files

**Files:**
- Create: `crates/saveslot-app/src/query_tab/file.rs`
- Modify: `query_tab.rs`, `main_window.rs`, `actions.rs`, `keymap.rs`, `saveslot-store/src/db.rs` (table `file_recovery(path TEXT PRIMARY KEY, text TEXT, saved INTEGER)`), `saveslot-store/src/drafts.rs`

**Produces:** `QueryTab::file() -> Option<&FileBinding>` where `FileBinding { path: PathBuf, disk: TextFile, state: FileState }`, `FileState { Clean, Dirty, ChangedOnDisk, Gone }`; `MainWindow::open_file(path, window, cx)`; actions `SaveFile` (Ctrl+S), `SaveFileAs`.

- [ ] **Step 1:** UI tests: `opening_a_file_twice_focuses_its_tab`, `saving_writes_the_file_and_clears_the_marker`, `an_outside_change_reloads_a_clean_tab`, `an_outside_change_asks_for_a_modified_tab_and_keeps_the_text`, `a_file_deleted_outside_keeps_the_text_and_asks_before_recreating`, `unsaved_file_changes_come_back_after_a_restart_and_the_copy_goes_on_save`, `closing_a_modified_file_asks`, `quitting_with_modified_files_asks`.
- [ ] **Step 2:** FAIL. **Step 3:** Implement. A file tab has no draft slot. Disk is re-checked when the tab gains focus, before a save and on watcher events (Task 14). `Ctrl+S` in an ordinary console offers *Save as*. **Step 4:** Pass.

### Task 9: Mappings

**Files:** Modify `query_tab.rs`, `query_tab/file.rs`, `files_panel.rs` (context menu *Data source…*), `workspace_state.rs`

**Produces:** `WorkspaceState::mapping_for(path) -> Mapping`, `set_mapping(path, Option<Mapping>)`.

- [ ] **Step 1:** UI tests: `a_folder_mapping_is_shown_on_its_files`, `changing_the_mapping_rebinds_analysis` (an unknown column becomes known after switching schema), `a_file_mapped_to_another_data_source_does_not_run`, `the_mapping_is_saved_in_workspace_toml_with_a_relative_path`.
- [ ] **Step 2:** FAIL. **Step 3:** Implement the toolbar control and ruling 2. **Step 4:** Pass.

### Task 10: Workspace settings layers, and two machines

**Files:**
- Modify: `query_tab/language.rs` (code style, inspections, templates), `extractors.rs`, `profile_connections.rs` (virtual keys from `.saveslot/virtual.toml` for workspace sources)
- Create: `crates/saveslot-app/src/workspace_two_machines_ui_tests.rs`, `docs/user/workspaces.md`
- Modify: `CONTEXT.md`, `CLAUDE.md` (vocabulary: *workspace*, *main window*)

**Produces:** `WorkspaceState::layer(name: &str) -> Option<String>`, appended after the config folder's text in `load_layers`.

- [ ] **Step 1:** Tests: `the_workspace_code_style_wins_over_yours`, `a_broken_workspace_layer_is_reported_and_yours_still_applies`, `a_workspace_never_changes_guards_or_confirmations`, and `a_workspace_opens_on_a_second_machine_with_only_passwords_missing` (write with config folder A, open with B: sources, mappings, code style, virtual keys equal; `secret_for` is `None`; no file under `.saveslot/` contains the password).
- [ ] **Step 2:** FAIL. **Step 3:** Implement and write the user page (opening a folder, files, mappings, data sources, scratches, what is safe to commit). **Step 4:** Pass.

---

## 17d: local history

### Task 11: The history store

**Files:**
- Create: `crates/saveslot-store/src/file_history.rs`
- Modify: `db.rs` (tables `history_blob(hash BLOB PRIMARY KEY, content BLOB)`, `file_history(id INTEGER PRIMARY KEY, key TEXT, hash BLOB, reason TEXT, label TEXT, created INTEGER)`), `settings.rs` (`history_minutes = 5`, `history_days = 30`, `history_max_mb = 200`)

**Produces:**

```rust
pub enum SnapshotReason { Save, Run, External, Interval, Refactor, Migration, Restore, Manual }
pub struct HistorySnapshot { pub id: i64, pub key: String, pub reason: SnapshotReason, pub label: Option<String>, pub created: i64 }
pub struct FileHistory { .. }
impl FileHistory {
    pub fn add(&self, key: &str, text: &str, reason: SnapshotReason, label: Option<&str>) -> Result<Option<i64>, StoreError>; // None: same as the last
    pub fn list(&self, key_or_folder: &str) -> Vec<HistorySnapshot>;   // newest first; a folder includes deleted files
    pub fn text(&self, id: i64) -> Option<String>;
    pub fn set_label(&self, id: i64, label: Option<&str>) -> Result<(), StoreError>;
    pub fn delete(&self, id: i64) -> Result<(), StoreError>;
    pub fn prune(&self, days: u32, max_bytes: u64, now: i64) -> Result<usize, StoreError>;
}
```

Keys are `file:<absolute path>` and `console:<profile id>/<slot>`.

- [ ] **Step 1:** Tests: `the_same_text_is_stored_once`, `an_unchanged_text_adds_no_snapshot`, `pruning_drops_old_and_oversize_but_keeps_labelled`, `a_folder_lists_files_that_are_gone`, `a_restore_is_byte_for_byte`.
- [ ] **Step 2:** FAIL. **Step 3:** Implement. **Step 4:** Pass.

### Task 12: Taking snapshots and showing them

**Files:**
- Create: `crates/saveslot-app/src/history_view.rs`, `history_ui_tests.rs`
- Modify: `query_tab.rs`, `query_tab/file.rs`, `files_panel.rs`, `schema_compare_tab.rs` (migration scripts), `settings_view.rs`, `actions.rs`

**Produces:** `snapshot_before(paths: &[PathBuf], label: &str, cx)` (used by Task 16), action `ShowHistory`.

- [ ] **Step 1:** UI tests: `save_run_and_outside_change_each_add_a_snapshot`, `editing_adds_one_after_the_interval`, `show_history_diffs_a_snapshot_against_the_text`, `restoring_is_itself_a_snapshot`, `a_deleted_file_can_be_restored_from_its_folder`, `a_migration_script_gets_a_labelled_snapshot`.
- [ ] **Step 2:** FAIL. **Step 3:** Implement: list with time, reason and label; `DiffView::text` against the current text or a second snapshot, computed off the UI thread; *Restore*, *Label…*, *Delete*. Docs: `docs/user/workspaces.md` "Local history". **Step 4:** Pass.

---

## 17c: index, search, usages, bookmarks

### Task 13: Symbols

**Files:** Create `crates/saveslot-lang/src/symbols.rs`

**Produces:** `pub enum SymbolKind { Statement, Cte, Created, Referenced }`, `pub struct Symbol { pub kind, pub name: String, pub offset: usize, pub line: u32 }`, `pub fn symbols(text: &str, dialect: saveslot_sql::Dialect) -> Vec<Symbol>`.

- [ ] **Step 1:** `symbols_are_found_in_every_dialect` (per dialect: a `CREATE TABLE`, `CREATE VIEW`, a CTE, a `SELECT … FROM`, quoted names in that dialect's quoting, a `DELIMITER` script for MySQL) and `broken_sql_still_yields_what_parsed`.
- [ ] **Step 2:** FAIL. **Step 3:** Implement on the CST. **Step 4:** Pass.

### Task 14: The index and the watcher

**Files:**
- Create: `crates/saveslot-store/src/index.rs`, `watch.rs`
- Modify: `saveslot-store/Cargo.toml` (`notify = "=9.0.0"`; `saveslot-lang` is **not** a dependency of the store: symbols come in as a function)

**Produces:**

```rust
pub struct IndexEntry<S> { pub stamp: (u64, Option<SystemTime>), pub symbols: Vec<S> }
pub struct FileIndex<S> { .. }  // by RelPath; S: Serialize + DeserializeOwned
impl<S> FileIndex<S> {
    pub fn rebuild(root: &Path, parse: &dyn Fn(&RelPath, &str) -> Vec<S>, cancel: &AtomicBool) -> Self;
    pub fn update(&mut self, root: &Path, changed: &[PathBuf], parse: ..);
    pub fn load(cache: &Path, root: &Path, parse: .., cancel: ..) -> Self; // stale entries are re-read
    pub fn save(&self, cache: &Path) -> io::Result<()>;
}
pub struct Watcher { .. }
impl Watcher {
    pub fn start(roots: &[PathBuf]) -> Watcher;           // polling when watching fails
    pub fn drain(&self) -> Vec<PathBuf>;
    pub fn fallback(&self) -> Option<&str>;               // why it polls
}
```

`Symbol` gains `Serialize`/`Deserialize`.

- [ ] **Step 1:** Tests: `random_churn_leaves_the_index_equal_to_a_rebuild` (create, edit, rename, delete files and folders in seeded random order), `a_stale_cache_is_reread`, `the_watcher_reports_a_new_file`, `polling_reports_changes_too`, `saveslot_local_is_not_indexed`.
- [ ] **Step 2:** FAIL. **Step 3:** Implement. The app drains every 500 ms from a background task. **Step 4:** Pass.

### Task 15: Files and Symbols in Search Everywhere

**Files:** Modify `palette.rs`, `workspace_state.rs`, `actions.rs`, `keymap.rs`; test `explorer_ui_tests.rs` or new `navigation_ui_tests.rs`

**Produces:** `PaletteTab::{Files, Symbols}`, `Target::{File(PathBuf), Symbol { path: PathBuf, offset: usize }}`, actions `GoToFile` (Ctrl+Shift+N), `GoToSymbol` (Ctrl+Alt+Shift+N).

- [ ] **Step 1:** Tests: `go_to_file_opens_the_match`, `go_to_symbol_lands_on_the_line`, `the_tabs_are_empty_without_a_workspace`, keymap conflict test still passes.
- [ ] **Step 2:** FAIL. **Step 3:** Implement with the palette's existing fuzzy matcher. Show the watcher's fallback warning once. **Step 4:** Pass.

### Task 16: Usages and rename across the workspace

**Files:**
- Create: `crates/saveslot-app/src/usages_panel.rs`, `rename_preview.rs`, `workspace_rename_ui_tests.rs`
- Modify: `query_tab/language.rs`, `main_window.rs`

**Consumes:** `saveslot_lang::{search, rename_plan, apply_edits, SearchSource}`, `write_all_or_none`, `snapshot_before`.
**Produces:** `fn workspace_sources(cx) -> Vec<SearchSource>`: every indexed file (mapped dialect), open consoles, drafts and model sources; open tabs supply their editor text.

- [ ] **Step 1:** Tests: `renaming_a_table_rewrites_closed_files_too` (500 files, 37 referencing), `unticked_files_are_not_touched`, `a_file_that_changed_since_the_search_stops_the_whole_rename`, `each_rewritten_file_has_a_labelled_snapshot_taken_first`, `an_open_modified_tab_is_edited_in_the_editor_not_on_disk`, `the_search_shows_progress_and_can_be_cancelled`.
- [ ] **Step 2:** FAIL. **Step 3:** Implement the Find panel and the preview tree with checkboxes; search runs on the background executor. **Step 4:** Pass.

### Task 17: Bookmarks

**Files:**
- Create: `crates/saveslot-core/src/bookmarks.rs`, `crates/saveslot-store/src/bookmarks.rs`, `crates/saveslot-app/src/bookmarks_panel.rs`, `bookmarks_ui_tests.rs`
- Modify: `query_tab.rs`, `sidebar.rs`, `actions.rs`, `keymap.rs`

**Produces:** `pub enum BookmarkTarget { Line { key: String, line: u32 }, Object(ObjectRefKey) }`, `pub struct Bookmark { pub target, pub mnemonic: Option<char>, pub text: String }`, `pub fn move_lines(lines: &[u32], old: &str, new: &str) -> Vec<Option<u32>>`; store in `.saveslot/local/bookmarks.toml`, or `<config>/bookmarks.toml` outside a workspace. Actions `ToggleBookmark` (F11), `ToggleMnemonicBookmark`, `ShowBookmarks`.

- [ ] **Step 1:** Tests: `a_bookmark_follows_lines_inserted_above`, `a_deleted_line_drops_its_bookmark`, `a_mnemonic_moves_to_the_new_place`, UI `bookmarks_show_in_the_window_and_jump`, `an_object_bookmark_reveals_it_in_the_explorer`.
- [ ] **Step 2:** FAIL. **Step 3:** Implement; margin marks with `create_gutter_decorations_collection`. Docs: `docs/user/search-and-navigation.md`. **Step 4:** Pass.

---

## 17e: read-only Git

### Task 18: Status and HEAD

**Files:**
- Create: `crates/saveslot-store/src/git.rs`, `tests/fixtures/git/` (built by the test with `git`, skipped when `git` is missing)
- Modify: `saveslot-store/Cargo.toml` (`gix = { version = "=0.90.0", default-features = false, features = ["status","index","excludes","parallel","sha1"] }`)

**Produces:**

```rust
pub enum GitState { Added, Modified, Deleted, Untracked, Ignored }
pub enum Head { Branch(String), Detached(String) }   // short id
pub struct GitStatus { pub head: Head, pub files: HashMap<PathBuf, GitState> } // absolute paths
pub fn git_status(folder: &Path, cancel: &AtomicBool) -> Result<Option<GitStatus>, GitUnreadable>; // Ok(None): not a repository
pub fn head_text(folder: &Path, file: &Path) -> Result<Option<String>, GitUnreadable>;
```

- [ ] **Step 1:** Tests: `status_matches_git_on_modified_staged_untracked_ignored_and_deleted`, `a_detached_head_shows_a_short_id`, `a_folder_inside_a_larger_repository_uses_the_right_paths`, `a_clean_filter_in_the_repository_is_never_run`, `nothing_under_dot_git_changes`, `a_submodule_does_not_break_status`, `a_broken_index_is_one_notice`.
- [ ] **Step 2:** FAIL. **Step 3:** Implement with `gix::sec::Trust::Reduced`; check `cargo fetch --offline` needs no download. **Step 4:** Pass.

### Task 19: Changed lines

**Files:** Modify `crates/saveslot-core/src/text_diff.rs`

**Produces:** `pub enum LineChange { Added, Modified, Deleted }`, `pub fn line_changes(head: &str, current: &str) -> Vec<(Range<usize>, LineChange)>` (byte ranges in `current`; a deletion is an empty range).

- [ ] **Step 1:** `markers_match_git_diff_unified_0` over committed fixtures (pairs of texts with `git diff --unified=0` hunk headers: edits at the start and end, no final newline, CRLF, multibyte text).
- [ ] **Step 2:** FAIL. **Step 3:** Implement on `similar`. **Step 4:** Pass.

### Task 20: Git in the app

**Files:**
- Create: `crates/saveslot-app/src/git_ui_tests.rs`
- Modify: `workspace_state.rs`, `files_panel.rs`, `query_tab/file.rs`, `main_window/status_bar.rs`, `actions.rs`

**Produces:** action `DiffWithHead`; status refreshed on watcher events and on focus, one run at a time.

- [ ] **Step 1:** UI tests: `changed_files_are_coloured_and_named`, `markers_update_as_you_type`, `diff_with_head_opens`, `the_branch_is_in_the_status_bar`, `an_unreadable_repository_shows_one_line_and_no_dialog`.
- [ ] **Step 2:** FAIL. **Step 3:** Implement. Colour is never the only sign: each changed file also carries a letter (A, M, D, U). Docs: `docs/user/workspaces.md` "Git". **Step 4:** Pass.

---

## Closing

### Task 21: Verify and record

- [ ] ADR-089 `docs/decisions/ADR-089-workspaces-implementation.md`: the rulings above, the history and index formats, the `trash` choice. Bump the next free number in CLAUDE.md.
- [ ] `docs/design.md`: crate duties for workspaces. Phase docs are **not** ticked.
- [ ] Check `CHANGELOG.md` has the user lines and the Internal ones.
- [ ] `cargo fmt --all --check`; `cargo clippy --workspace --all-targets -- -D warnings`; `./scripts/check-deps.sh`; `cargo test --workspace`. Expected: all clean; report any failure by name.
- [ ] Build and look at the Files window, a file tab, history, search and Git markers in the real app; say what was not seen.
