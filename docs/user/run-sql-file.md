# Run a SQL file

Run a `.sql` file of any size against a database: a migration, a seed file, or a plain-SQL dump. SaveSlot reads the file a piece at a time, so a file of several gigabytes runs with little memory. It runs in the background with its progress in **Background tasks**.

For a script you run often, a [run configuration](workspaces.md#run-configurations) is usually the better choice: it runs in the editor, shows results, asks for parameters and has transaction modes, for files up to 8 MiB. Use **Run SQL script…** for larger files, or to go on working meanwhile.

## Where

**Schema tree → right-click a database → Run SQL script…**

## Options

- **File:** the script. It must be UTF-8 (a byte order mark is fine). SaveSlot stops at the first byte that is not valid UTF-8 and names its position.
- **When a statement fails:**
  - **Stop** (the default): stop at the failing statement. The task fails and names the statement, its line and the error.
  - **Continue and log:** log the error in the task's log and go on with the next statement. The task ends with how many statements failed.
- **Run in a single transaction:** run the whole script inside `BEGIN … COMMIT`.
  - With **Stop**, a failure rolls everything back: nothing of the script is kept.
  - With **Continue**, each statement gets a savepoint, so a failed statement is undone alone and the others are committed at the end.
  - Statements that cannot run in a transaction (`CREATE DATABASE`, `VACUUM`, `CREATE INDEX CONCURRENTLY`) fail when this is on.
- **Production connections** need a confirmation before the script runs. **Read-only connections** refuse to run scripts.

Without a single transaction, every statement is committed as it runs, except where the script itself opens a transaction. If the script ends with a transaction still open, SaveSlot rolls it back and says so in the log.

## Progress and cancelling

The task shows how much of the file has been read and how many statements have run. **Stop** in Background tasks cancels the running statement and runs no more. With a single transaction, nothing is kept; without one, the statements that finished before it stay committed.

Scripts run with no statement timeout, even when the connection has one: a long migration statement should not be cut off halfway.

## What is skipped

- **psql commands** (lines starting with `\`, such as `\connect` or `\set`) are skipped and listed in the log. SaveSlot is not psql.
- **`COPY … FROM stdin`** with data inline in the file cannot run this way: the statement is reported as failed. Restore such a dump with **Restore…** (see [Dump and restore](dump-restore.md)), which runs `psql`.

## Server notes

- **CockroachDB** commits an open transaction before a schema change by default (`autocommit_before_ddl`, version 25.1 and later). For a single-transaction script, SaveSlot turns this off on the script's session, so a failed script also undoes its `CREATE TABLE`.
- **SQLite** runs the script on the database file. `ATTACH` and `PRAGMA` work as usual.
