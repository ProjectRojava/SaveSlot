# ADR-101: Run configurations run in the editor, and a shared one can only make a run safer

- **Status:** Accepted (v0.10).

## Context

People run the same scripts again and again: a monthly report, a clean-up, a check before a release. Each time they pick the data source, the schema and the transaction mode, and type the same values. A run configuration keeps all of that under a name, on one computer or shared in a workspace. Phase 17g planned to run them with the runner behind **Run SQL script…**.

A shared configuration is written by somebody else and committed to a repository, like the rest of a workspace (ADR-085).

## Decision

1. **A run happens in the editor.** It opens the file's tab, sets database, schema, transaction mode and stop on error on it, and runs the whole text the way a run by hand does. Results, parameters (ADR-029), guard rails (ADR-026), the production confirmation and the query history are the same code, so nothing can go around them. The settings stay visible on the tab.
2. **The limit is the editor's: 8 MiB.** A larger file names **Run SQL script…** instead.
3. **Nothing runs unasked.** On another data source SaveSlot offers to switch, and after the switch it shows the script and runs nothing. An open transaction, a running statement or a schema that cannot be set refuse before anything is changed.
4. **What was chosen is what runs.** The files are read again before a run. If the configuration, or the connection behind its data source, is not the one that was listed, nothing runs.
5. **A shared configuration may hold less.** It names a file inside the workspace and a data source of the workspace. It cannot name an attached folder or a connection of one computer.
6. **A shared configuration cannot lower safety.** On a connection tagged production, by the user or by the file, its Auto-commit becomes Smart, and the output says so. A `${name}` value is SQL text, so the parameter dialog always shows it with the final statement. It has no setting for guard rules, confirmations, read-only or timeouts.
7. **No secrets.** A parameter whose name looks like a secret is never written, not even its name, and is asked for on each run. A value that looks like a key, or a URL with a password, is refused.
8. **Two files of one form.** `.saveslot/run.toml`, and `run.toml` in the config folder, which follows ADR-096. Each change is made to one entry of the file as it is then: comments, unknown keys and a colleague's changes stay. An entry that was changed or deleted since it was opened is replaced only after a question.
9. **Two keys for the data source,** `source` for one of the workspace and `connection` for one of this computer. An id in a committed file can be a copy of one of the user's own, and must not reach that connection.
10. **A configuration always runs a file.** Made from a console, it gets a copy of the text as a file of its own, in Scratches or the workspace folder, when it is saved. What the console holds later, and whether it is still open, does not matter. The file never replaces another one, and its name is not one that an open tab or another configuration takes for its own: a tab with old text would run in its place, or a broken configuration would come back with another script. When the script is missing, SaveSlot offers another file or the tab in front, and moving a script to the trash says which configurations it breaks.
11. **No run by accident.** The second click of a double click on the button does nothing. In search a configuration comes before the actions only when it fits what was typed clearly better, since choosing one runs a whole script.

## Found on the way

`SET search_path` was sent to every engine, and its failure was not looked at. On MySQL and MariaDB a file mapped to a schema ran in the old one. The statement now comes from the dialect (`Dialect::choose_schema_sql`), and a run stops when it fails.

## Rejected

- **Running in the background** with the script runner: any size, but no parameters, no results, no transaction modes, and only part of the guard rails.
- **Each configuration chooses** between the two: twice the work, and half of the settings would apply to only one of them.
- **A configuration tied to a console.** This was built first. Closing the console broke the configuration, and one reused for something else ran that under the old name.
- **The script inside the configuration, or hidden in the local database.** Both need a second editor. The first makes `run.toml` hard to review, the second cannot be seen, searched or shared.
- **Running right after a switch of the data source.** The user chose to connect, not to run there.

## Consequences

- One file that should run on several data sources must not be mapped to one: a mapped file runs only there.
- Renaming a file with another program breaks its configurations until the file is chosen again. Renaming it in the Files window does not.
- To change what a configuration runs, its file is edited. The console it came from has no part in it.
- Deleting a configuration leaves its file, and renaming it does not rename the file.
- The configuration used last is kept per workspace on this computer, never in the workspace.
