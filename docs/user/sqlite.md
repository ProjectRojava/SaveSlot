# SQLite files

SaveSlot opens **SQLite** database files with the same schema browser, data grid, editing, SQL editor and export as PostgreSQL and CockroachDB.

## Opening a file

1. **New connection** → *Database type* → **SQLite file**. The server, TLS, route and password fields go away; a *File* section appears.
2. Choose the file:
   - **Browse…** picks an existing database file.
   - **New file…** picks where to create one. *Open* switches to *Create the file if missing*; the file is created when you first connect (or test the connection).
   - **Recent files** lists the files of the connections you saved (newest first, up to 10). Click one to use it.
3. *Open* sets how the file is opened:

| Open | Behaviour |
|---|---|
| Read and write | The file must exist. |
| Read only | SQLite itself refuses every write (`25006`). Same as turning on *Read-only*. |
| Create the file if missing | Creates an empty database on connect. Cannot be combined with *Read-only*. |

An empty *Name* takes the file name. **Test connection** opens the file and reports e.g. `SQLite 3.x.y · 3 ms` (the bundled SQLite version); a file that is not a SQLite database is refused at connect, not at the first query.

The status bar shows the file path where server connections show `user@database` and TLS.

## What you see

- The database is `main`. Attached databases (`ATTACH DATABASE`) and `temp` (once you create something in it) appear as schemas.
- Tables, views and virtual tables are listed; virtual tables are read-only.
- *DDL* shows the statements SQLite stored for the table and its indexes and triggers.
- Values are shown as text: blobs as `\x` followed by hex, numbers as SQLite prints them. SQLite is dynamically typed: a column declared `INTEGER` can hold text. The grid does not yet flag such values.

## Editing

Editing works as for the other engines (see [Editing data](editing-data.md)): buffer changes, review the exact SQL, apply in one transaction.

- Rows are identified by the primary key. A table without one is edited through its hidden `rowid` (not possible for `WITHOUT ROWID` tables, which always have a key, or when real columns named `rowid`, `_rowid_` and `oid` hide it).
- Values are sent as text and converted by the column's type affinity, so `12` typed into an `INTEGER` column is stored as an integer, and `abc` stays text rather than silently becoming `0`.
- SQLite has no true/false type. In a column declared `BOOLEAN`, true is stored as `1` and false as `0`.
- If a row changed since you loaded it, nothing is applied and the row is marked as a conflict. There are no automatic retries.

## Cancel, timeouts and locks

- **Cancel** stops the running statement immediately (`57014`).
- The statement timeout of the editor applies as for the other engines.
- If another program holds a write lock on the file, a statement waits up to 5 seconds, then fails with `55P03` (*lock not available*). Try again once the other program is done.

## Limits

- Foreign keys are enforced (`PRAGMA foreign_keys = ON`).
- There are no isolation levels to pick (*Begin* starts a plain transaction) and no row estimates in the schema browser.
- A path is always a file path: `file:` URIs and their options are not interpreted.
