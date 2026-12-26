# ADR-097: A DDL folder is a data source with a session and no server

- **Status:** Accepted (v0.10).

## Context

Many teams keep their database's structure as `.sql` files in Git. SaveSlot could only show a structure by connecting to a server, apart from one side of a schema compare. A folder of such files is now a data source: browsed, completed against, compared, and never run. The design is in `docs/superpowers/specs/2026-12-25-ddl-folder-data-sources-design.md`.

## Decision

1. **A session without a server.** The folder opens a `SessionHandle` that is handed a model (`set_structure`), answers questions about structure from it and refuses every statement, edit, load and schema change with "{name} is a folder of DDL files, so nothing runs here." Hiding actions in the app is for clarity; this refusal is the guarantee. The host, proxy, TLS settings and password of such a profile are never used. `saveslot-pg` does not depend on `saveslot-schema`: the app reads the files (`saveslot-store`), builds the model (`read_ddl`) and hands it to each session, again after a change on disk.
   **Why the session was not made optional:** it would have changed about 150 places in over 30 files, much of it query, editing and administration code the feature does not touch, shortly before the freeze. A separate window would have meant a second explorer, search, editor and completion.
2. **One capability, `RUNS_STATEMENTS`.** All five engines have it; a DDL folder has only `SCHEMAS`. The UI asks it and never the engine (ADR-017). The profile's `engine` is the dialect of the files only.
3. **Profile format.** A profile with a `ddl` table (`path`, `schema`, `read_first`) is a DDL folder.
   - `connections.toml` is version 2 with `needs = "0.10.0"` (ADR-096). Without that, 0.9 would take the entry for a PostgreSQL connection and drop its folder on the next save.
   - `workspace.toml` is format 2 only once it holds a DDL folder, and reading never raises it, so a team that does not use folders can keep working with 0.9.
   - **The price:** every save writes version 2, folder or not. Going back to 0.9 sets `connections.toml` aside and starts with an empty list; the file is kept.
   - The folder's path joins a workspace data source's password key only for DDL folders, so existing keys do not change.
4. **A stable database name.** The explorer shows one database under the data source's name, but the name it is stored under is set once, when the folder is added. Virtual keys, mappings and drafts are kept under it and survive a rename.
5. **Committed files cannot point outside.** In `workspace.toml` the path is relative, written with `/`, and `.` is the workspace folder. Absolute paths and `..` are left out with a warning. The real path, links followed, is checked again before every read, since a link can appear at any time. `read_first` follows the same rules inside the folder. Links below the folder are not followed, and the folder is never written to.
6. **No cached model.** The files are the source and are close. The whole folder is read again on a change, since later statements alter earlier objects; if the model is the same, nothing in the window changes.
7. **Places are kept beside the model, not in it.** Which file and line create an object (`Places`) is returned next to the model. In it, every added line above an object would make the model differ, for the diff, the snapshots and the check in point 6.
8. **Compare.** A saved folder is read in its own dialect, schema and order. One schema is compared. When both sides are files, it is the default schema of the first saved folder.

## Consequences

- A statement the reader does not understand is missing from the model. It is listed with its file and line (ADR-067).
- A line shown for an object is the file's on disk. With unsaved lines above the statement, the cursor lands that many lines too high.
