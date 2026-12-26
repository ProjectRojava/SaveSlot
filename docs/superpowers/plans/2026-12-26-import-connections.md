# Import Connections Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** People bring their connections from DBeaver, DataGrip and Beekeeper Studio in one step, after a preview, without SaveSlot reading a password.

**Architecture:** `saveslot-core::foreign` turns the text of a file, or rows of `app.db`, into a list of `Found` connections with typed notes and refusals, and judges them against the existing list. `saveslot-store::foreign` finds and reads the files. A dialog in `saveslot-app` shows the preview, and the connection list writes what was chosen in one go.

**Tech Stack:** Rust 2024, GPUI Kit `=0.12.0`, `serde_json` and `rusqlite` (both there). New direct dependency of `saveslot-core`: `roxmltree = "0.21"` (0.21.2 is already in `Cargo.lock` through `usvg`).

**Spec:** `docs/superpowers/specs/2026-12-26-import-connections-design.md`. Its rules are cited below as R1–R18.

## Global Constraints

- CLAUDE.md applies: no `unwrap`/`expect`/failing index on file data, no file access while drawing, texts in `en-US.ftl` in sentence case, unused code deleted.
- **No password is kept, shown or logged.** DBeaver's `credentials-config.json` and Beekeeper Studio's `.key` are never opened. No message, note, report or log line quotes a URL or the value of a URL parameter.
- The other tool's files are only read. Text files: at most `MAX_TEXT_FILE` (8 MiB). `app.db`: at most 256 MiB.
- Imported TLS is never weaker than it was (R6).
- Test files are made up by us. The sample files of other projects (AGPL) are not copied.
- Tests use temporary folders, never the real config folders of the tools on this computer.
- Work on `v0.10` in this checkout, no worktree. No commits: a task ends with its tests green. `CHANGELOG.md` changes in the same task as the code.
- Run independent test suites side by side, for example `cargo test -p saveslot-core foreign` and `-p saveslot-store foreign` after one shared build.

## Decided while planning

- **A readable user name in DBeaver's file is used.** Older versions and shared projects have `configuration.user` in plain text. Only a missing one is asked for.
- **Two rows are compared only when both have a user** (SQLite files always). `app` and `admin` on one database are two connections, and must not block each other before the names are typed.
- **`credentials-config.json` is refused by name, before it is opened,** also when it is picked by hand. This is the one exception to telling the tool from the content.
- **PostgreSQL through a socket file is not importable.** SaveSlot has socket files for MySQL and MariaDB only.
- **Keys that are not PEM** (`.pk8`, `.der`, `.p12`, `.pfx`) are left out together with their certificate, with a note. So is a certificate without its key: SaveSlot refuses to save one without the other.
- **When a URL and the tool's TLS settings differ, the stricter one counts.**
- **Sign-in is always "password from the keychain",** also with a client certificate. The certificate is sent either way.
- **Notes and refusals are enums in core.** The texts are made at the UI edge, so no reader can put a value of the file into a message by accident.

## Review Focus

1. The user picks `credentials-config.json` with **Choose file…**: refused, unopened, and pointed to `data-sources.json` (Task 5).
2. A password in a URL (`jdbc:postgresql://u:pw@h/db?password=pw&sslpassword=pw`) with a second mistake in the same URL: neither the report nor the error shows it (Task 1).
3. DBeaver stores the port as text (`"5432"`), and a hand-edited file as a number, or `"abc"`: the first two work, the third is not importable instead of getting the default port (Task 2).
4. Beekeeper Studio is running with unsaved pages in its write-ahead log: a connection added a moment ago is in the list, and no file of it changes (Task 4).
5. The import is confirmed after the list changed underneath, for example the workspace was closed or reloaded: judged again when it is saved, nothing is written twice (Task 6).

---

### Task 1: What was found, JDBC URLs and TLS

**Files:** create `crates/saveslot-core/src/foreign.rs`, `foreign/jdbc.rs`, `foreign/tls.rs`, `foreign/tests.rs`; modify `crates/saveslot-core/src/lib.rs` (`pub mod foreign;`)

**Interfaces — produces** (all `pub` in `saveslot_core::foreign`):

```rust
pub enum Tool { DBeaver, DataGrip, BeekeeperStudio }

/// Something that did not come along. Shown in the row and in the report.
pub enum Note {
    ProxyUser, TlsVerifiesHostToo, CertificatesNotFiles, ClientKeyFormat, CertificateWithoutKey,
    SignInMethod, StartupSql, ShellCommands, FolderShortened,
    Parameters(Vec<String>),            // names only
}
/// Why a row starts without a tick (R2).
pub enum Caution { SshTunnel, OtherTunnel }
/// Why a row cannot be imported (R1, R5).
pub enum Refusal {
    Engine(String),                     // the driver's name
    NoAddress, BadPort, SeveralHosts, Variable, SocketFile, UnknownTlsMode,
    MissingProfile, CloudWorkspace, MissingFile(PathBuf),
}
pub enum State { Ready, Unticked(Caution), Refused(Refusal) }

pub struct Found {
    pub profile: ConnectionProfile,     // folder and colour inside; user empty when not known
    pub address: String,                // "Goes to"; no user, no parameters
    pub notes: Vec<Note>,
    pub state: State,
}
```

- `pub(crate) fn jdbc::parse(url: &str, engine: EngineKind) -> Result<JdbcParts, Refusal>` with `JdbcParts { host, port: Option<u16>, database, user: Option<String>, file: Option<PathBuf>, tls: TlsWanted, notes: Vec<Note> }`
- `pub(crate) struct TlsWanted { mode: Option<TlsMode>, ca, cert, key: Option<PathBuf> }`, `fn stricter(self, other: TlsWanted) -> TlsWanted`, `fn apply(self, p: &mut ConnectionProfile, notes: &mut Vec<Note>)`: `None` becomes `Prefer`; `VerifyCa` on MySQL and MariaDB becomes `VerifyFull` with `TlsVerifiesHostToo`
- `pub(crate) fn fit_folder(path: &str) -> (Option<String>, bool)`: what `folders::normalize_path` accepts, and whether anything was cut (R10)

- [ ] **Step 1: Failing tests** in `foreign/tests.rs`:
  - `a_jdbc_url_is_read`: a table of URL → host, port, database: `jdbc:postgresql://db.example.com:5433/shop`; `jdbc:postgresql://localhost/app` (port `None`); `jdbc:postgresql://[::1]:5432/a`; `jdbc:mysql://h/a%20b` → `a b`; `jdbc:mariadb://h:3307/`; `jdbc:sqlite:/tmp/app.db` → `file`
  - `a_url_that_cannot_be_one_connection_is_refused`: `jdbc:postgresql://a,b/db` and `jdbc:mysql://a:1,b:2/db` → `SeveralHosts`; `jdbc:postgresql://${host}/db` → `Variable`; `jdbc:postgresql://h:99999/db` → `BadPort`; `jdbc:sqlite::memory:` and `""` → `NoAddress`; `jdbc:oracle:thin:@h` for PostgreSQL → `NoAddress`
  - `tls_in_a_url_is_never_weakened`: `sslmode=disable` and `allow` → `Prefer`; `ssl=true` → `VerifyFull`; `sslmode=require` → `Require`; `sslmode=nonsense` → `UnknownTlsMode`. MySQL `sslMode=REQUIRED` → `Require`, `VERIFY_CA` → `VerifyFull` with the note, `VERIFY_IDENTITY` → `VerifyFull`, `useSSL=true&requireSSL=true` → `Require`, with `verifyServerCertificate=true` → `VerifyFull`. MariaDB `sslMode=trust` → `Require`
  - `the_stricter_tls_setting_counts`: `Require` with `VerifyFull` either way round → `VerifyFull`
  - `a_password_in_a_url_goes_nowhere`: for `jdbc:postgresql://u:S3cret@h/db?password=S3cret&sslpassword=S3cret&foo=S3cret` and the same with port `x`, `format!("{:?}", parse(…))` has no `S3cret`; the first has `Parameters(["foo"])` and user `u`
  - `keys_that_are_not_pem_are_left_out`, `a_certificate_needs_its_key`
  - `a_folder_is_cut_to_what_fits`: 9 levels → 8, a name of 70 characters → 64 without splitting a character
  - property test `no_url_makes_the_reader_panic` (any text after `jdbc:mysql:` and `jdbc:postgresql:`)
- [ ] **Step 2:** `cargo test -p saveslot-core foreign`: does not compile.
- [ ] **Step 3: Implement.** Strip `jdbc:` and use the `url` crate as `ConnectionProfile::from_url` does; look for several hosts and `${` before parsing, because `url` rejects or changes both. An error of `url` becomes a `Refusal` without its text.
- [ ] **Step 4:** the same command passes; `cargo clippy -p saveslot-core --all-targets -- -D warnings`.

### Task 2: DBeaver

**Files:** create `crates/saveslot-core/src/foreign/dbeaver.rs`, `foreign/dbeaver_tests.rs`

**Interfaces — consumes** Task 1. **Produces** `pub fn read_dbeaver(text: &str) -> Result<Vec<Found>, Unreadable>` and, in `foreign.rs`, `pub enum Unreadable { NotRecognised, Encrypted, Damaged }`

Keys, from DBeaver's source: `connections.<id>` has `provider`, `driver`, `name`, `folder`, `read-only`, `configuration`. In it: `host`, `port`, `database`, `url`, `configurationType` (`URL` or `MANUAL`), `user`, `type` (`dev`, `test`, `prod`), `color` (`r,g,b`), `auth-model`, `config-profile`, `config-profile-source`, `handlers`, `bootstrap`, `events`. A handler has `enabled` and `properties`. `network-profiles.<id>` has `handlers` in the same form.

Drivers: `postgres-jdbc`, `postgres-timescale-jdbc` → PostgreSQL; `postgres-cockroach-jdbc` → PostgreSQL with `expected_flavor` Cockroach and default port 26257; `mysql5`, `mysql8` → MySQL; `mariaDB` → MariaDB; `sqlite_jdbc` → SQLite (`database` is the file). Anything else → `Refusal::Engine`.

- [ ] **Step 1: Failing tests:**
  - `each_supported_driver_becomes_its_engine`, `another_driver_is_listed_not_imported` (`postgres-redshift-jdbc`, `oracle_thin`)
  - `the_url_counts_when_the_connection_is_set_up_by_url`, and when `host` is missing
  - `a_port_is_text_or_a_number` (Review Focus 3)
  - `a_readable_user_is_used_and_a_missing_one_is_left_empty`; a `password` beside it is in no `Debug` text
  - `tls_follows_the_handler`: `postgre_ssl` with `sslMode` `verify-ca` → `VerifyCa`; without a mode → `VerifyFull`; `enabled: false` → `Prefer`. `mysql_ssl` with `ssl.verify.server` → `VerifyFull`, else `Require`. Files from `ssl.ca.cert`, `ssl.client.cert`, `ssl.client.key`; `ssl.keystore` or a `….value` key → `CertificatesNotFiles`
  - `a_socks_proxy_comes_along_without_its_user`: `socks_proxy` with `socks-host`, `socks-port` → `Transport::Socks5 { user: None, .. }` and `ProxyUser`
  - `a_tunnel_leaves_the_row_unticked`: `ssh_tunnel` → `SshTunnel`; an unknown enabled handler → `OtherTunnel`; a disabled one → `Ready`
  - `a_network_profile_is_followed`: its handlers are added to the connection's own (corrected after the review: they do not replace them); one that is not in the file → `MissingProfile`
  - `types_and_colours_become_tags`: `prod` → `Prod` even with a `color`; `test` → `Staging`; `dev` → `None`; `color` `"200,30,30"` → `Custom([200, 30, 30])`; a broken colour → `None`
  - `read_only_stays_read_only` (the same test in Tasks 3 and 4)
  - `what_is_never_carried_over_is_named`: `bootstrap` with SQL → `StartupSql`; an enabled entry in `events` → `ShellCommands`; `auth-model` other than `native` → `SignInMethod`
  - `an_encrypted_or_broken_file_says_so`: text that does not start with `{` → `Encrypted`; `{` cut off → `Damaged`; `{}` → `NotRecognised`; one entry of a wrong shape does not lose the others
  - property test `no_text_makes_the_reader_panic`
- [ ] **Step 2:** `cargo test -p saveslot-core foreign::dbeaver` fails.
- [ ] **Step 3: Implement** over `serde_json::Value`, so an unexpected shape costs one row and not the file.
- [ ] **Step 4:** passes, clippy clean.

### Task 3: DataGrip

**Files:** create `crates/saveslot-core/src/foreign/datagrip.rs`, `foreign/datagrip_tests.rs`; modify `crates/saveslot-core/Cargo.toml`, `Cargo.lock`, `THIRD-PARTY-NOTICES.md` (`scripts/gen-notices.py`)

**Interfaces — consumes** Task 1, `Unreadable`. **Produces** `pub fn read_datagrip(main: &str, local: Option<&str>, places: &Places) -> Result<Vec<Found>, Unreadable>`, `pub struct Places { pub home: PathBuf, pub project: Option<PathBuf> }`

- [ ] **Step 1: Check the format first.** Ask the owner for a `dataSources.xml` and `dataSources.local.xml` from a current DataGrip with one connection each for PostgreSQL, CockroachDB, MySQL, MariaDB and SQLite, one with TLS and one with SSH, names and hosts made up. Compare the element names, the `driver-ref` values and the TLS modes with the list below and correct it. **Without such a file, go on, and say in the final report that DataGrip was not checked against a real export.**

  Expected: `<data-source name uuid group-name>` with `<driver-ref>` (text, or a `ref` attribute), `<jdbc-url>`, `<user-name>`, `<driver-properties><property name value>`. In the local file, matched by `uuid`: `<user-name>`, `<ssh-properties><enabled>`, `<ssl-config>` with `<enabled>`, `<mode>` (`REQUIRE`, `VERIFY_CA`, `VERIFY_FULL`), `<ca-cert>`, `<client-cert>`, `<client-key>`. Drivers: `postgresql`, `cockroach`, `mysql`, `mysql.8`, `mariadb`, `sqlite.xerial`. Paths may start with `$USER_HOME$` or `$PROJECT_DIR$`.
- [ ] **Step 2: Failing tests:** `the_local_file_adds_user_tls_and_ssh` (and wins over a user in the main file); `without_the_local_file_the_rest_is_read`; `both_forms_of_the_driver_are_read`; `folders_come_from_the_group`; `paths_with_a_variable_are_filled_in`, and `$PROJECT_DIR$` without a project → `Variable`; `tls_without_a_mode_checks_everything`; `an_unknown_tls_mode_is_refused`; `a_data_source_without_a_url_is_refused` (`NoAddress`); `another_database_is_listed_not_imported` (`oracle`, `mongo`); `a_document_type_is_refused` (→ `Damaged`); `two_entries_with_one_uuid_are_both_listed`; property test `no_text_makes_the_reader_panic`.
- [ ] **Step 3:** `cargo test -p saveslot-core foreign::datagrip` fails; implement with `roxmltree` (its default refuses a DTD).
- [ ] **Step 4:** passes; clippy; `./scripts/check-deps.sh`; `cargo deny check licenses`.

### Task 4: Beekeeper Studio

**Files:** create `crates/saveslot-core/src/foreign/beekeeper.rs`, `foreign/beekeeper_tests.rs`, `crates/saveslot-store/src/foreign.rs`, `foreign/app_db.rs`, `foreign/tests.rs`; modify `crates/saveslot-store/src/lib.rs`, `newer.rs`

**Interfaces — consumes** Task 1. **Produces:**
- core: `pub struct BeekeeperRow { id: i64, name, kind, host, username, database, socket, ca, cert, key, colour, options: Option<String>, port: Option<i64>, folder: Option<i64>, workspace: i64, socket_on, ssl, check_certificate, ssh, read_only: bool }`, `pub struct BeekeeperFolder { id: i64, name: String, parent: Option<i64> }`, `pub fn read_beekeeper(rows: Vec<BeekeeperRow>, folders: &[BeekeeperFolder]) -> Vec<Found>`
- store: `pub(crate) fn app_db::read(path: &Path) -> Result<(Vec<BeekeeperRow>, Vec<BeekeeperFolder>), ForeignError>`; `newer::open_to_read(path: &Path) -> Option<Connection>`, taken out of `newer_database`: read-only, and immutable when there is no write-ahead log

Kinds: `postgresql`, `psql`, `postgres`, `cockroachdb`, `mysql`, `mariadb`, `sqlite` (`defaultDatabase` is the file).

- [ ] **Step 1: Failing tests, core:** `each_kind_becomes_its_engine`; `another_kind_is_listed_not_imported` (`sqlserver`, `redis`); `tls_without_files_is_not_checked_there_either` (`ssl`, no files, `check_certificate` true → `Require`); `tls_with_files_is_checked` (→ `VerifyFull`; false → `Require`); `nested_folders_become_a_path`, and a folder that is its own ancestor ends instead of looping; `a_cluster_becomes_the_routing_option` (`{"cluster":"x"}` on CockroachDB → `options["options"] = "--cluster=x"`); `a_socket_works_for_mysql_only`; `ssh_leaves_the_row_unticked`; `a_cloud_workspace_is_refused` (`workspace` not −1); `colours_have_names` (`default` and unknown → `None`; `red`, `orange`, `yellow`, `green`, `blue`, `purple`, `pink` → `Custom`)
- [ ] **Step 2: Failing tests, store,** on databases built in the test:
  - `encrypted_columns_are_not_asked_for`: the text of the query has none of `password`, `sshPassword`, `sshKeyfilePassword`, `sshBastionPassword`, `url`, `iamAuthOptions`, `azureAuthOptions`
  - `an_older_database_has_fewer_columns`: no `connection_folder`, `options`, `readOnlyMode`, `connectionFolderId`
  - `a_running_beekeeper_is_read_and_left_alone` (Review Focus 4): WAL mode, a row committed by a connection that stays open is found; `app.db` and `app.db-wal` keep their bytes
  - `another_sqlite_file_is_not_recognised`; `a_database_that_is_too_large_is_refused` (`set_len` over 256 MiB, never opened)
- [ ] **Step 3:** both commands fail; implement. Read the columns that exist with `PRAGMA table_info`, then name only those.
- [ ] **Step 4:** `cargo test -p saveslot-core foreign` and `cargo test -p saveslot-store` pass, the tests of `newer` included; clippy.

### Task 5: Find the files, and tell what they are

**Files:** `crates/saveslot-store/src/foreign.rs`, `foreign/places.rs`, `foreign/tests.rs`, `lib.rs`

**Interfaces — consumes** Tasks 2–4. **Produces** (`pub` in `saveslot_store`):
- `struct ForeignFile { pub tool: Tool, pub label: String, pub path: PathBuf }`
- `struct ForeignRoots { pub home, pub config, pub data: PathBuf }`, `ForeignRoots::system() -> Option<Self>` (`directories::BaseDirs`)
- `fn find_foreign(roots: &ForeignRoots) -> Vec<ForeignFile>`
- `fn read_foreign(path: &Path, home: &Path) -> Result<(Tool, Vec<Found>), ForeignError>`
- `enum ForeignError { Credentials, Encrypted, NotRecognised, Damaged, TooLarge, Io(std::io::Error) }`

Places, under `data`, `config` and `home` as in the spec: every `data-sources*.json` in `DBeaverData/workspace6/*/.dbeaver/`, labelled with the project; the DataGrip folder with the highest version **number** (`2025.10` is after `2025.2`), its `options/dataSources.xml` and `projects/*/.idea/dataSources.xml`; `beekeeper-studio/app.db`. On Linux also `~/.var/app/io.dbeaver.DBeaverCommunity/data`, `~/.var/app/com.jetbrains.DataGrip/config`, `~/.var/app/io.beekeeperstudio.Studio/config` and `~/snap/<name>/current`.

- [ ] **Step 1: Failing tests:** `the_usual_places_are_found` (a made-up home per system; order DBeaver, DataGrip, Beekeeper Studio); `the_newest_datagrip_is_used`; `nothing_installed_finds_nothing`; `the_content_says_which_tool` (each file under another name); `picking_the_local_file_reads_the_one_beside_it` (`dataSources.local.xml` → `dataSources.xml`); `the_credentials_file_is_never_opened` (Review Focus 1: a **folder** of that name gives `Credentials`, not an I/O error); `missing_files_refuse_their_row` (SQLite file and each certificate → `MissingFile`; a relative path → `MissingFile`); `a_marker_password_is_nowhere` (put in every place each format has for one, then looked for in the `Debug` text of the result and of every error); `reading_changes_nothing` (bytes and times before and after).
- [ ] **Step 2:** `cargo test -p saveslot-store foreign` fails; implement. Tell the tool by the first bytes after a byte-order mark: `SQLite format 3\0`, `{`, `<`.
- [ ] **Step 3:** passes; clippy.

### Task 6: Judge and save

**Files:** create `crates/saveslot-core/src/foreign/review.rs`, `foreign/review_tests.rs`; modify `crates/saveslot-app/src/workspace_state.rs`, `connection_manager.rs`, `workspace_ui_tests.rs`, `ui_tests.rs`

**Interfaces — produces:**
- core: `pub struct Choice { pub ticked: bool, pub user: String }`; `pub enum Verdict { Ready, NeedsUser, Have(String), SameAs(usize), NotShareable(Vec<String>), Refused }`; `pub fn first_choices(found: &[Found]) -> Vec<Choice>`; `pub fn review(found: &[Found], choices: &[Choice], existing: &[&ConnectionProfile], in_workspace: bool) -> Vec<Verdict>`; `pub fn chosen(found: &[Found], choices: &[Choice], existing: &[&ConnectionProfile], in_workspace: bool) -> Vec<ConnectionProfile>`
- app: `WorkspaceState::add_sources(&mut self, store: &Store, profiles: &[ConnectionProfile]) -> Result<Vec<Uuid>, String>`: one save, the document as it was on failure; shares its checks with `save_source` through a private function
- app: `ConnectionManager::import(&mut self, found: &[Found], choices: &[Choice], in_workspace: bool, cx: &mut Context<Self>) -> Result<usize, String>`; `ConnectionManager::saved_in(&self, in_workspace: bool) -> Vec<&ConnectionProfile>`, used by `duplicate_of` too

- [ ] **Step 1: Failing tests, core:** `a_target_the_user_has_cannot_be_imported` (names the existing one); `two_rows_with_one_target_only_the_first_ticked_one_counts` (and unticking it frees the second); `users_decide_what_is_the_same` (same address without users → both `NeedsUser`; `app` and `app` → `SameAs(0)`; `app` and `admin` → both `Ready`); `sqlite_needs_no_user`; `a_taken_name_gets_a_number` (`Shop`, then `Shop (2)`, `Shop (3)`, also between imported rows, ignoring case); `a_workspace_refuses_what_it_cannot_share` (client certificate → `NotShareable`; the same row is `Ready` on this computer); `chosen_leaves_out_what_is_not_ready`; `every_import_has_a_new_id_and_the_keychain`.
- [ ] **Step 2: Failing tests, app:** `an_import_is_written_once_and_selected`; `a_failed_import_changes_nothing` (`connections.toml` replaced by a folder: `Err`, the list and the file as before); `a_failed_workspace_import_changes_nothing`; `an_import_into_the_workspace_is_read_back`; `a_list_that_changed_is_judged_again` (Review Focus 5: a connection with the same target saved after the preview is not doubled; a closed workspace gives an error, not a connection on this computer).
- [ ] **Step 3:** fails; implement. `import` calls `chosen` itself with the list as it is then. It saves first and changes the list only when that worked, unlike `persist`, which reports afterwards.
- [ ] **Step 4:** `cargo test -p saveslot-core foreign` and `cargo test -p saveslot-app -- import workspace` pass; clippy.

### Task 7: The dialog

**Files:** create `crates/saveslot-app/src/import_connections_dialog.rs`, `import_connections_ui_tests.rs`; modify `main.rs`, `actions.rs`, `keymap/catalogue.rs`, `connection_manager.rs`, `locales/en-US.ftl`, `docs/user/customization.md` if its generated table lists the command

**Interfaces — consumes** Tasks 5 and 6. **Produces** the action `ImportConnections` (area `Connections`, "Import connections", no keys, found at "Import… button of the connection list"; also in `WORKS_WITHOUT_SERVER`), and `ConnectionManager::open_import(&mut self, window, cx)`. Tests hand in made-up `ForeignRoots` through `ImportConnectionsDialog::new(manager, roots: Option<ForeignRoots>, window, cx)`.

Texts that are fixed (the rest follows the spec's sketch):

| Where | Text |
|---|---|
| Button, title | Import… / Import connections |
| Below the list | Passwords are not imported. SaveSlot asks when you connect. |
| SSH | Uses an SSH tunnel, which SaveSlot does not have. Without it, this may reach a different database. |
| Have it already | You already have it as "{ $name }" |
| `Credentials` | This file holds DBeaver's passwords, so SaveSlot does not open it. Choose data-sources.json in the same folder. |
| `Encrypted` | DBeaver encrypted this project, so SaveSlot cannot read it. |
| Nothing found | No connections of DBeaver, DataGrip or Beekeeper Studio were found in their usual places. Choose the file yourself. |

- [ ] **Step 1: Failing UI tests:** `import_lists_what_was_found` (names, addresses, notes and ticks as in the spec's sketch); `a_missing_user_is_typed_once_for_all` (only ticked rows without one change; the button goes on); `the_button_says_why_it_is_off`; `a_row_becomes_a_duplicate_while_the_user_is_typed`; `a_row_that_cannot_be_imported_cannot_be_ticked` (mouse and Space); `choosing_a_file_replaces_the_list` (`simulate_path_prompt_response`), and one that cannot be read keeps the list and shows the text; `a_late_file_does_not_replace_a_newer_choice`; `the_place_is_offered_only_with_a_workspace`, and changing it judges the rows again; `after_the_import_the_report_names_what_was_left_out` (and copies it; no report when nothing was left out); `a_failed_write_keeps_the_dialog_open`; `import_works_with_the_keyboard` (open, tick, type a user, import); `labels_do_not_share_an_id` (`labels_sharing_an_id` is empty); `nothing_is_looked_for_before_the_dialog_opens`; `an_empty_list_offers_the_import_too`.
- [ ] **Step 2:** `cargo test -p saveslot-app import_connections` fails; implement. Files are found and read with `cx.background_spawn`, never in `render`. The keymap tests name every list a new action has to be in.
- [ ] **Step 3:** `cargo test -p saveslot-app -- import_connections keymap` passes three times.
- [ ] **Step 4: Look at it.** Run the app with `SAVESLOT_CONFIG_DIR` set to a temporary folder and made-up files chosen with **Choose file…**; check both themes, a long name, 100 rows and a narrow window. Say in the report if this was not possible.

### Task 8: Documents and the whole check

- [ ] An ADR with the next free number (102 when this was written): passwords and the credentials file, SSH unticked, TLS never weaker, targets compared only with a user, all or nothing. Rejected: decrypting for user names, importing SSH connections ticked. Update the next free number in `CLAUDE.md`.
- [ ] `docs/user/connections.md` (importing; what is not carried over; why DBeaver's user names are typed), `docs/user/interface.md` (the button), phase 17h (link this plan; tick nothing), the spec (what "Decided while planning" changed), `CHANGELOG.md`: one line under **Added** for users, and `### Internal` lines.
- [ ] Start the test servers (`docker compose -f dev/docker-compose.yml --profile secure --profile seeded up -d --wait`) and set the ten variables of CLAUDE.md. `cargo fmt --all`; `cargo clippy --workspace --all-targets -- -D warnings`; `cargo test --workspace`, built once and then run in parts side by side where they do not share a server; the import UI tests three times; `./scripts/check-deps.sh`; `cargo deny check`.
- [ ] Import from the current version of each tool that is installed, with the owner's consent, into a temporary config folder. Name the tools this was not done for.
