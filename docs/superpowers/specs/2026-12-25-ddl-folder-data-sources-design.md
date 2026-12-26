# A folder of DDL files is a data source

Phase 17f (SC-11), first of the v0.10 features. Size: a project. It touches the profile format, the
driver's session, the explorer, the editor and schema compare.

Decisions marked **(owner)** were made by the owner. The rest are our calls, open to correction.

## Intent

Many teams keep their database's structure as `.sql` files in Git. SaveSlot can only show a structure
by connecting to a server. After this, the folder itself can be opened: browse it, write SQL against
it, and find where it and a real database differ. (Assumption: the owner did not state the reason;
this is ours.)

## Goals

- Add a folder and a dialect as a data source, on this computer or in a workspace.
- Browse it in the explorer; opening an object goes to its file and line.
- Files mapped to it complete and resolve against it.
- Compare it with a live database, in both directions.
- It follows the files, and lists what could not be read with file and line.

## Non-goals

- Running anything. A script mapped to a DDL folder completes and never runs **(owner)**.
- Pairing a folder with a database, so that a script takes its schema from one and runs on the other.
  This can be added later without breaking saved files.
- Editing the schema through dialogs, or writing compare results back into the files.
- Reading more kinds of statement than `read_ddl` does today (ADR-067).
- Comparing several schemas at once, or two live databases without a snapshot (ADR-068).

What would make this a failure even if it works: a folder that looks complete while part of it was
silently not read, or a button that seems to act on a database when there is none.

## Approaches

1. **Reuse the main window** (chosen by the owner). The folder opens in the normal window, over a
   session with no server that refuses every statement; what needs a server is hidden. SQLite already
   sits behind the same session interface without a server. Search, diagrams, completion and file
   tabs come with it. The cost: every action has to be checked for hiding.
2. **Make the session optional.** A more exact model, but a change in roughly 150 places in over 30
   files, much of it query, editing and administration code this feature does not otherwise touch,
   shortly before the freeze.
3. **A separate window.** Nothing to hide, but a second explorer, search, editor and completion to
   build and keep in step.

## Behaviour

### Adding one

The connection form's type switch gets **DDL folder** beside PostgreSQL/CockroachDB, MySQL/MariaDB and
SQLite:

```
Type      [ PostgreSQL | MySQL | SQLite | DDL folder ]
Name      Shop schema
Folder    ~/code/shop/db                         [Choose…]
Dialect   [ PostgreSQL ▾ ]
Schema    public            for names written without one
Read first
          types.sql
          tables/
```

- Dialect is one of the five engines. Schema starts as the dialect's own default. MySQL and MariaDB
  have none, so there the field is required.
- **Read first** is optional: files or subfolders inside the folder, one per line, read in that order.
  Everything else follows in name order, as compare reads files today. It is needed when, say,
  `indexes/` sorts before `tables/`. An entry that does not exist is reported as a problem.
- Server, security, proxy and session fields do not apply and are not shown. Name, folder in the list
  and colour work as for any connection.
- **Test** reads the folder and says what it found: "42 objects in 2 schemas, 3 statements not read".
- In the connection list the row shows the dialect's icon, the words "DDL folder" and the path.

### The window

- The explorer shows one database, named after the data source, with the schemas and objects the files
  define. Everything that only needs structure stays: search, find usages, bookmarks, dependencies,
  diagram, compare, model snapshot, Generate SQL, Copy DDL.
- Everything that needs a server is **hidden**, not greyed: table data, search data, run, explain,
  transactions, import, export of rows, copy, test data, dump and restore, run SQL file, new and
  modify dialogs, drop, comments, grants, maintenance, administration, read levels, sessions.
- This covers menus, toolbars, Find Action and shortcuts alike. An action reached some other way is
  refused with: "Shop schema is a folder of DDL files, so nothing runs here."
- The status bar shows "DDL folder · PostgreSQL" where a server's version stands, no latency, and the
  number of problems.

### Opening an object

- Enter or double-click opens the file with the caret on the statement that created the object. So do
  Search Everywhere and Go to definition in the editor.
- Columns, indexes, constraints and partitions without a statement of their own go to their table's.
- An object changed later (`ALTER TABLE`) still goes to its `CREATE`.

### Scripts and mapping

- A mapped file completes, resolves and shows errors against the folder while that folder is the open
  data source, as with any other. Opened elsewhere, it shows today's banner with **Switch to Shop
  schema**.
- The DDL files themselves, opened from this window, use the same model.
- Consoles work for drafting. There is no Run.

### Problems

A **Problems** tab lists what was not read: file, line, reason and the start of the statement. Clicking
a row opens the place. It opens from the count in the status bar.

- **Not read** (the model lacks something the file says) is shown by default and counted.
- **Skipped** (data, settings, transaction statements) is behind a "Show skipped" switch and not
  counted.
- A file that is not UTF-8 or cannot be opened is one problem; the other files are still read.

### Following the files

- A change on disk is picked up within about a second, whether SaveSlot or another program made it.
  Unsaved editor text does not count until it is saved.
- The whole folder is read again on a change, since later statements alter earlier objects. If the
  result is the same, nothing in the window changes; expanded rows and the selection stay.
- If the folder disappears or becomes unreadable, the last good structure stays with a notice.
  **Refresh** tries again.
- Where the system cannot watch, SaveSlot polls and says so, as for workspaces.

### Compare

- In a live database's window, each side of **Compare schema…** gets a fourth choice, **DDL source**,
  listing the saved folders, global and of the open workspace. Picking a loose folder stays.
- A saved folder is read in its own dialect, schema and order. Dialects that cannot be compared are
  refused, as snapshots are today.
- Both directions work. When the database is the side that changes, the script opens in a console. When
  the folder is, the script can be copied or saved; it is not written into the files.
- In the folder's own window, compare offers its schemas, snapshots and other folders. A live database
  is compared from its own window, since SaveSlot connects to one data source at a time.
- What the files hold that was not read is listed above the result, as today.

## Constraints

- **Nothing runs.** The session itself refuses every statement, edit, load and schema change. Hiding is
  for clarity; the refusal is the guarantee, and is tested on its own.
- **A workspace's folder path is relative and stays inside the workspace** (`.` is the workspace folder
  itself). Absolute paths and `..` are ignored with a warning, and so is a path that leads out through
  a link, so a committed file cannot make SaveSlot read elsewhere. Links inside the folder are not
  followed. `read_first` follows the same rules within the folder. Paths are written with `/`.
- **Read-only on disk.** This feature never writes to the folder.
- Folders over 32 MB of `.sql` are refused, as in compare today.
- Reading is off the UI thread and stops when the window closes.
- The UI asks capabilities, never the engine or "is this a folder" (ADR-017).

## Formats

These are frozen in v0.10 (Phase 18.6).

```toml
[[connections]]            # or [[data_source]] in workspace.toml
id = "…"
name = "Shop schema"
engine = "postgres"        # the dialect

[connections.ddl]
path = "/home/ana/code/shop/db"     # relative to the workspace in workspace.toml
schema = "public"
read_first = ["types.sql", "tables/"]
```

- `connections.toml` goes to version 2 with `needs = "0.10.0"` (ADR-096). Without that, 0.9 would take
  the entry for a PostgreSQL connection and drop its folder on the next save. The price: going back to
  0.9 sets the file aside and starts with an empty list; the file is kept.
- `workspace.toml` goes to format 2 only once it holds a DDL folder, so teammates on 0.9 can still
  change workspaces that do not use this. Reading a file never raises its format.
- A workspace data source is known by a key derived from its target. The folder joins that key only for
  DDL folders: existing keys must not change, or stored passwords, history and drafts would be lost.

## How it fits together

- **Reading** (`saveslot-schema`, pure): `read_ddl` also returns where each object was created, and
  takes the files in the order given; the caller sorts them. Its rules do not otherwise change.
- **Files** (`saveslot-store`): the folder reader moves here from the compare tab, so both use one. It
  reports unreadable files instead of stopping at the first.
- **Session** (`saveslot-pg`): a new kind behind `SessionHandle`, holding a model it is given. It
  answers questions about structure from that model and refuses the rest. Diagram, Generate SQL and
  compare read through the session, so they work without branches of their own. The driver does not
  depend on `saveslot-schema`: the app reads the files and hands over the model.
- **Capability**: one new flag, "runs statements", set for all five engines and not for a DDL folder.
- **App**: the form, the hiding, the Problems tab, opening at the file, the watcher, the compare side.
- The cached model in `saveslot.db` is not used for folders. The files are the source, and are close.

## Done when

- Unit: a model from a fixture folder, with locations; read order; reading again after an edit changes
  only what the edit changed; the profile and workspace formats round-trip; existing workspace keys are
  unchanged; a workspace path that leads outside is ignored.
- Session: every command that would run, write or load is refused, for each dialect.
- A test walks every action in the keymap and fails when one is neither marked as working without a
  server nor hidden, so an action added later cannot be forgotten.
- Integration: a folder is compared with live PostgreSQL, CockroachDB, SQLite, MySQL and MariaDB; the
  migration is applied; comparing again shows no difference.
- UI: browse, open at the line, completion in a mapped file, no Run, Problems, a file changed outside,
  compare from a live window.
- ADR-097 (the session with no server, and the formats), `docs/user/schema-tools.md`,
  `docs/user/workspaces.md`, `docs/user/connections.md`, `CONTEXT.md` (**DDL folder**) and
  `CHANGELOG.md` are updated.

## Left to the builder

Names of types and the capability, how the session is served, how the watcher is shared with an open
workspace, the layout of the Problems tab, and the wording beyond what is quoted here.
