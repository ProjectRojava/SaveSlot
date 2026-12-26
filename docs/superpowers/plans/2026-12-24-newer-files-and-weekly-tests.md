# Newer files and weekly tests Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** An older SaveSlot stops with an explanation when a newer one saved its files, upgrades from every tagged release are tested, and the weekly tests pass on every server version.

**Architecture:** `saveslot-store` gains one module that reads only the format number of each local file and one error every save path shares. `saveslot-app` asks it first thing in `main` and opens a small window instead of the app. Schema compare treats a view's column qualifiers as noise when the view reads a single table.

**Tech Stack:** Rust 2024, `toml`/`toml_edit`, `rusqlite`, GPUI Kit, GitHub Actions.

**Spec:** `docs/superpowers/specs/2026-12-24-newer-files-and-weekly-tests-design.md`

## Global Constraints

- The check runs before anything is read or written; a newer file is never renamed or overwritten.
- Files checked: `settings.toml`, `connections.toml`, `virtual.toml`, `diagrams.toml`, `workspaces.toml` (config folder), `saveslot.db` (data folder). `.saveslot/` does not change.
- A damaged file is not a newer file: it is set aside and reported as today.
- `needs` is the first release that reads the format and changes only with the format number: settings `0.8.0`, connections `0.1.0`, virtual and diagrams `0.7.0`, workspaces and database `0.9.0`.
- No `unwrap`/`expect` on file data. No new dependency. UI strings live in `crates/saveslot-app/locales/en-US.ftl`.
- Every task adds its line to `CHANGELOG.md` under `## [Unreleased]`, in the same commit.
- Commits go to the local `v0.10` branch. Pushing needs the owner's word.
- Slow suites: build once, then run independent suites side by side; at most three database servers at a time.

## Review Focus

1. A newer file whose other values this version cannot parse: still "newer", never "damaged" (Task 3).
2. A newer database whose last changes sit only in its `-wal` file: still found (Task 3).
3. A first start with no files: no window, and the check creates nothing (Task 3).
4. A `needs` value that is not a version (long text, markup, a number): the window says "a newer SaveSlot" (Task 3).
5. Closing the window with its close button instead of **Quit**: the app ends rather than living on without a window (Task 4).

---

### Task 1: Views from PostgreSQL 15 compare equal

**Files:**
- Modify: `crates/saveslot-schema/src/normalize.rs` (`normalize_view`, `normalize`, tests)
- Modify: `.github/workflows/integration.yml` (job `db`)
- Modify: `CHANGELOG.md`

**Interfaces:**
- Produces: `fn without_only_table(tokens: &mut Vec<String>)`, private, called by `normalize_view` only, after the database and schema names are removed.

- [ ] **Step 1: Write the failing test** in `normalize.rs`:

```rust
#[test]
fn a_view_of_one_table_is_equal_with_and_without_its_name_on_columns() {
    let n = |sql: &str| normalize_view(sql, "db", "s");
    for (a, b) in [
        ("SELECT t2.id FROM t2", "SELECT id FROM t2"),
        ("SELECT t2.id FROM s.t2;", "SELECT id FROM t2"),
        ("SELECT x.id FROM t2 x WHERE x.id > 0", "SELECT id FROM t2 x WHERE id > 0"),
        ("SELECT \"T\".id FROM \"T\"", "SELECT id FROM \"T\""),
        ("SELECT t.a FROM t WHERE t.a IS DISTINCT FROM t.b", "SELECT a FROM t WHERE a IS DISTINCT FROM b"),
    ] {
        assert_eq!(n(a), n(b), "{a} vs {b}");
    }
    for (a, b) in [
        ("SELECT a.id FROM a JOIN b ON a.id = b.id", "SELECT id FROM a JOIN b ON a.id = b.id"),
        ("SELECT t.id FROM t, u", "SELECT id FROM t, u"),
        ("SELECT t.id FROM t WHERE EXISTS (SELECT 1 FROM u WHERE u.id = t.id)",
         "SELECT t.id FROM t WHERE EXISTS (SELECT 1 FROM u WHERE u.id = id)"),
        ("SELECT t.f(id) FROM t", "SELECT f(id) FROM t"),
        ("SELECT id FROM t", "SELECT id FROM u"),
        ("SELECT t.id FROM t", "SELECT t.qty FROM t"),
    ] {
        assert_ne!(n(a), n(b), "{a} vs {b}");
    }
}
```

- [ ] **Step 2:** Run `cargo test -p saveslot-schema normalize`. Expected: FAIL on the first pair.
- [ ] **Step 3: Implement `without_only_table`.** It acts only when the text has exactly one `select`, and exactly one `from` outside parentheses that does not follow `distinct`. After that `from` comes an optional `only`, a possibly qualified name and an optional alias (with or without `as`); then the text must end or go on with `where`, `group`, `order`, `having`, `limit`, `offset`, `fetch`, `window`, `for` or `;`. The name is the alias, else the last part of the table's name. Remove `name .` wherever the token before is not `.` and the token after the next one is not `(`. In every other case it changes nothing.
- [ ] **Step 4:** Run `cargo test -p saveslot-schema`. Expected: PASS, `a_views_text_from_two_servers_is_equal` and `real_differences_survive` included.
- [ ] **Step 5: Run the property test on every pull request.** In `integration.yml`, job `db`, after the "Integration tests" step, add a step named `Schema comparison, 8 random pairs` with the same `SAVESLOT_TEST_PG_URL` and `SAVESLOT_TEST_CRDB_URL`: `cargo test --locked -p saveslot-conformance --test ddl_property -- --nocapture`. Check the file parses: `ruby -ryaml -e 'YAML.load_file(".github/workflows/integration.yml")'`.
- [ ] **Step 6:** CHANGELOG, `Fixed`: "PostgreSQL 15 and older: comparing schemas with a newer server no longer reports a view of one table as different when it is the same." `Internal`: the pull request step.
- [ ] **Step 7: Commit** `Compare views of PostgreSQL 15 with newer servers`.

### Task 2: Upgrades from every tagged release

Done before Task 3 so the fixtures meet unchanged code first.

**Files:**
- Create: `crates/saveslot-store/tests/fixtures/write_fixture.rs` (the writer; a subfolder of `tests/`, so Cargo does not build it)
- Create: `crates/saveslot-store/tests/fixtures/releases/<v>/config/{settings,connections}.toml` and `<v>/data/saveslot.db` for `0.3.0` … `0.9.0`
- Create: `crates/saveslot-store/tests/upgrades.rs`
- Modify: `crates/saveslot-store/src/db.rs` (test only), `.gitattributes`, `CHANGELOG.md`

**Interfaces:**
- Consumes (the same in all seven releases): `Store::new`, `save_settings`, `save_connections(&[ConnectionProfile], &[FolderMeta])`, `open_db`, `history(db, max).append(HistoryEntry)`, `DraftStore::new(db).save(&Draft)`.
- Produces: `fn copy_of(release: &str) -> (tempfile::TempDir, Store)` in `upgrades.rs`.

- [ ] **Step 1: Write the writer.** `fn main()` takes the output folder as its only argument and writes: settings with `data.page_size = 250`, `data.null_text = "(none)"`, `data.timezone = "Europe/Berlin"`; one connection named `Shop`, host `db.example`, port `5433`, database `shop`, user `app`, folder `Prod/EU`, with the fixed id `6f1b0f9e-0000-4000-8000-000000000001`; one history entry (`ts` 1700000000, `SELECT * FROM orders`, `ok`, 3 rows); one draft (slot 1, title `Console 1`, text `SELECT 'draft';`, caret 7). It ends with `PRAGMA wal_checkpoint(TRUNCATE)`, so the `.db` file is complete by itself.
- [ ] **Step 2: Produce the fixtures.** For each tag: `git worktree add <scratchpad>/wt-<v> refs/tags/v<v>` (the full ref: a branch is also called `v0.9.0`), copy the writer to `crates/saveslot-store/examples/`, run `cargo run --locked -p saveslot-store --example write_fixture -- <output>` with one shared `CARGO_TARGET_DIR` in the scratchpad, one tag after another. Remove the seven worktrees afterwards. Expected: `PRAGMA user_version` is 2, 3, 5, 5, 7, 7, 9 and the settings `version` is 1, 1, 1, 1, 1, 2, 2.
- [ ] **Step 3:** `.gitattributes`: `crates/saveslot-store/tests/fixtures/releases/**/*.toml text eol=lf` and `crates/saveslot-store/tests/fixtures/releases/**/*.db binary`.
- [ ] **Step 4: Write the test** `files_of_every_release_open_with_nothing_lost`, over all seven releases on copies: no notice from `load_settings`, `load_connections` or `open_db`; the three settings values, all connection fields above, the history entry and the draft are equal to what was written; `db.schema_version()` equals that of a new database; no file name in either folder contains `.corrupt-`. Themes are not compared: 0.8 changed the default on purpose (ADR-081).
- [ ] **Step 5: Cover the format before 0.3** in `db.rs`: replace `migrations_run_from_every_earlier_version`, which only starts from an empty file, with a version that, for each `n` in `0..MIGRATIONS.len()`, applies the first `n` migrations by hand, sets `user_version = n`, adds a `kv` row when `n >= 1`, opens the file and asserts the current version, no notice, and the row still there.
- [ ] **Step 6:** Run `cargo test -p saveslot-store`. Expected: PASS. A failure here is a real upgrade bug: stop and report it before changing any fixture.
- [ ] **Step 7:** CHANGELOG `Internal` line. **Commit** `Test upgrades from the files of every release`.

### Task 3: The store recognises newer files and leaves them alone

**Files:**
- Create: `crates/saveslot-store/src/newer.rs`
- Modify: `crates/saveslot-store/src/{lib,settings,connections,profile_file,virtual_keys,diagrams,workspace,db}.rs`, `CHANGELOG.md`

**Interfaces:**
- Produces, exported from `lib.rs`:

```rust
/// A local file saved by a newer SaveSlot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewerFile {
    pub name: &'static str,
    pub path: PathBuf,
    /// The first release that reads it, when the file says so.
    pub needs: Option<String>,
}
impl Store {
    /// The files a newer SaveSlot saved, in the order of the design's list. Reads only.
    pub fn newer_files(&self) -> Vec<NewerFile>;
}
// StoreError gains:
#[error("{} was saved by a newer SaveSlot and was not changed.", .0.name)]
Newer(NewerFile),
```

- `pub(crate) fn newer_toml(path: &Path, name: &'static str, known: u32) -> Option<NewerFile>` and `pub(crate) fn newer_database(path: &Path, known: usize) -> Option<NewerFile>`.

- [ ] **Step 1: Write the failing tests** in `newer.rs`:
  - `each_newer_file_is_found_and_left_byte_for_byte`: for each of the six files alone, one format number higher and with `needs = "0.11.0"`: exactly that file is returned with `needs == Some("0.11.0")`, and its bytes and the folder's `.toml`/`.db` names are unchanged.
  - `every_newer_file_is_listed`: all six at once, in order.
  - `a_newer_file_this_version_cannot_parse_is_newer_not_damaged`: `version = 99` with `connections = "text"`; found.
  - `a_newer_database_with_changes_only_in_its_wal_is_found`: `user_version` raised in WAL mode, the writer still open, no checkpoint; found.
  - `current_older_missing_and_damaged_files_are_not_newer`: files as saved by this version, `version = 1`, no files at all (and the folders are not created), `= nope`, `version = "3"`, 20,000 bytes of `0xAB` as the database; the list is empty.
  - `a_needs_value_that_is_not_a_version_is_ignored`: `needs = 11`, `needs = "<b>x</b>"`, 100 digits; `needs == None`.
  - `saving_over_a_file_that_became_newer_fails_and_changes_nothing`: `save_settings`, `save_connections`, `save_virtual`, `save_diagram`, `save_workspace_user`, and `kv_set` on an open `LocalDb` whose `user_version` another connection raised: each returns `StoreError::Newer`, bytes (or the `kv` row) unchanged.
  - `loading_a_file_that_became_newer_does_not_rename_it`: the loaders and `LocalDb::open` return defaults (the database in memory) and a notice containing "newer"; no `.corrupt-` file appears.
  - `saved_files_say_which_release_they_need`: each saved file holds the value in Global Constraints; `kv_get("needs")` is `Some("0.9.0")` for a new database and for the 0.3.0 and 0.9.0 fixtures.
- [ ] **Step 2:** Run `cargo test -p saveslot-store newer`. Expected: does not compile (`newer_files` missing).
- [ ] **Step 3: Implement the check.** TOML: parse to `toml::Table` and look only at `version` (integer) and `needs`. Database: open with `SQLITE_OPEN_READ_ONLY`, read `PRAGMA user_version`, then the `needs` row of `kv`; any error means "not newer". Accept `needs` only when it is at most 20 characters of ASCII letters, digits, `.` and `-`, starting with a digit.
- [ ] **Step 4: Write `needs`.** A constant next to each format constant (`SETTINGS_NEEDS`, `CONNECTIONS_NEEDS`, …). Settings: in the first-start marker, in a fresh file and in `merge_into`. `ConnectionsFile` and `ProfileFile` get `needs: Option<String>` with `#[serde(default, skip_serializing_if = "Option::is_none")]`, before the lists. Database: set in the same transaction as each migration, and added when a current database has none.
- [ ] **Step 5: Guard loads and saves.** Loaders call `newer_toml` first and no longer rename a newer file; remove the now unused "newer" branches. `read_profile_file` returns `Err(StoreError::Newer)`, which its savers already pass on. `save_settings` and `save_connections` check before writing. `LocalDb::with` compares `user_version` with `MIGRATIONS.len()` before running its closure; `LocalDb::open` checks before `open_file`, so a newer database is never moved aside. Adjust `corrupt_or_newer_files_are_moved_aside_with_a_notice` and `newer_version_is_not_overwritten_silently` to the new behaviour.
- [ ] **Step 6:** Run `cargo test -p saveslot-store`. Expected: PASS, `upgrades` included.
- [ ] **Step 7:** CHANGELOG `Internal` line. **Commit** `Recognise files saved by a newer SaveSlot`.

### Task 4: The window

**Files:**
- Create: `crates/saveslot-app/src/newer_files.rs`, `docs/decisions/ADR-096-files-from-a-newer-saveslot.md`
- Modify: `crates/saveslot-app/src/main.rs`, `crates/saveslot-app/locales/en-US.ftl`, `docs/user/{settings,troubleshooting}.md`, `docs/decisions/ADR-081-pixel-themes.md`, `CLAUDE.md` (next free ADR: 097), `CHANGELOG.md`

**Interfaces:**
- Consumes: `Store::newer_files() -> Vec<NewerFile>`.
- Produces: `pub(crate) fn run(files: Vec<NewerFile>)`, which opens the window and returns when the app quits; `struct NewerFilesView`; `fn lines(files: &[NewerFile]) -> Vec<(String, String)>` (file name, what it needs).

Exact copy (messages `newer-files-*`):

| Where | Text |
|---|---|
| Title | `SaveSlot { $version } can't open your files` |
| Body | `A newer SaveSlot saved them. Nothing has been changed.` |
| Row, version known | `needs SaveSlot { $needs } or newer` |
| Row, version unknown | `needs a newer SaveSlot` |
| Footer, one version known for every row | `Install that version to carry on.` |
| Footer, otherwise | `Install the newest SaveSlot to carry on.` |
| Buttons | `Open folder`, `Quit` (primary) |

- [ ] **Step 1: Write the failing tests** in `newer_files.rs`: `lines_name_each_file_and_what_it_needs` (one row with a version, one without); `quit_and_the_close_button_both_end_the_app` (a `TestAppContext` window; `Quit` and a window close each reach the same `quit` path, observed through a `#[cfg(test)]` flag on the view).
- [ ] **Step 2:** Run `cargo test -p saveslot-app newer_files`. Expected: does not compile.
- [ ] **Step 3: Implement the view and `run`.** The window has no `AppState` (nothing may be opened): use only `gpui_kit::init`, `ui::load_fonts` and `theme::init_theme` with `None`, which follows the system's light or dark mode. **Open folder** calls `cx.reveal_path` on the first file. `on_window_should_close` quits. The same text goes to stderr with `eprintln!`.
- [ ] **Step 4: Wire `main`.** Right after `store` is made and before `load_settings`: `let newer = store.newer_files(); if !newer.is_empty() { return newer_files::run(newer); }`. Logging starts later on purpose: the log folder is not written either.
- [ ] **Step 5:** Run `cargo test -p saveslot-app -- newer_files i18n`, then once more. Expected: PASS twice.
- [ ] **Step 6: Look at it in a real window.** `SAVESLOT_CONFIG_DIR` and `SAVESLOT_DATA_DIR` set to a scratch folder holding a `settings.toml` with `version = 99` and `needs = "0.11.0"`; `cargo run -p saveslot-app`. Check the text, both buttons, the close button and light and dark mode, and that `shasum` of the file is unchanged. Repeat with a copy of the 0.9.0 fixture folders: the normal app opens.
- [ ] **Step 7: Docs.** ADR-096: context, the decision, `needs`, the two rejected approaches, and that 0.9 and earlier cannot be changed. `troubleshooting.md`: a section "SaveSlot can't open your files", with trying an older version beside a newer one through the two variables. `settings.md`: the "Going back to an older SaveSlot" note covers 0.9 and earlier, and points there for 0.10 on. ADR-081: a line pointing to ADR-096.
- [ ] **Step 8:** CHANGELOG `Added`: "SaveSlot stops with an explanation when a newer version saved its files, instead of setting them aside and starting empty. It changes nothing and names the version you need. This works from 0.10 on." **Commit** `Stop with an explanation when a newer SaveSlot saved the files`.

### Task 5: Prove it

**Files:** Modify `CHANGELOG.md` or code only for what this finds.

- [ ] **Step 1: The repository's checks.** `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `./scripts/check-deps.sh`, `cargo test --workspace` with the test servers of `dev/docker-compose.yml` and their variables; `saveslot-app` twice. Build once, then run the crates' suites side by side. Expected: all pass.
- [ ] **Step 2: 1,000 pairs on PostgreSQL 15.** Needs the image `postgres:15` from Docker Hub (about 163 MB): **ask the owner before downloading it.** Run the built `ddl_property` with `SAVESLOT_DDL_PAIRS=1000` against throwaway PostgreSQL 15 and 18 containers at the same time. Expected: `Postgres: 1000 schema pairs applied` from both. If the owner says no, say that version 15 is proven only by Step 3.
- [ ] **Step 3: One whole weekly run.** GitHub starts a workflow by hand only if its file exists on `main`, and `main` still has `nightly.yml`. So, **with the owner's go-ahead to push**: push a branch `weekly-check` made of `v0.10` plus one commit that renames `weekly.yml` back to `nightly.yml`, then `gh workflow run nightly.yml --ref weekly-check`. Expected: every job green, fuzzing included. Delete the branch afterwards.
- [ ] **Step 4:** Report what ran and what did not: the window is checked by eye on macOS only; Windows and Linux only through CI.
