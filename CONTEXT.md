# SaveSlot: domain vocabulary

One word per concept, the same in code, UI text and docs. Decisions are in `docs/decisions/`.

## Connections

- **Profile**: a saved connection. The explorer and some UI text call it a **data source**.
- **Session**: a live connection, served by one actor.
- **DDL folder**: a data source that is a folder of `.sql` files. It has structure and no server, so nothing runs on it.
- **Capability**: something an engine or server can do. The UI asks for capabilities, never for the engine.

## Data

- **Relation**: a table, view or anything else rows are read from.
- **Row identity** (**row key**): the columns that say which row is which.
- **Change set**: the edits waiting on a table. Until applied they are **pending changes**.
- **Plan**: the exact statements an apply will run; also a server's query plan.
- **Apply**: running a change set in one transaction.
- **Conflict**: the row no longer holds what was read, so nothing is applied.
- **Ambiguous commit**: the connection was lost at `COMMIT`; the changes may or may not be in.

## Work

- **Console**: a query tab that is not a file. Its unsaved text is a **draft**.
- **Recording**: what one run of a PL/pgSQL routine did, step by step, made to be replayed. The run itself is undone (ADR-106).
- **Step**: one statement about to run, or the end of a routine, with the variables at that moment.
- **Recorded copy**: the routine with a report in front of every statement. It exists only inside the run's transaction.
- **Main window**: the application window of a connected data source (code: `saveslot-app::main_window`).
- **Keymap**: the shortcuts in use: a **preset** (SaveSlot, DataGrip or VS Code) with the user's changes on top (ADR-100).
- **Area**: the place where a shortcut works, such as the SQL editor. The innermost area wins.

## Workspaces (ADR-085)

- **Workspace**: a folder opened as a SQL project, described by its `.saveslot/` folder.
- **Workspace data source**: a data source defined in the workspace and committed with it, never with a secret.
- **Global data source**: one of the user's own, outside any workspace.
- **Mapping**: which data source, database and schema a file or folder belongs to.
- **Run configuration**: a named way to run a script: SQL file, data source, database, schema, transaction mode, values. Its **place** is the workspace or this computer. Made from a console, it has a file of its own (ADR-101).
- **Scratch**: a file kept in the config folder, belonging to no workspace.
