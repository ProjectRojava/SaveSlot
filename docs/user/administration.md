# Administration

For PostgreSQL and CockroachDB, a database's **Database objects** group lists live views of the server: **Activity**, **Locks**, **Server settings**, **Top statements** and **Roles**. They read the server when they open and on **Refresh**; nothing is cached. Nothing changes the server unless you confirm it.

## Privileges

If your role may not see something, the view says which privilege it needs instead of showing an error:

- PostgreSQL: `pg_read_all_stats` (other users' sessions and statistics), `pg_signal_backend` (cancel or end another user's session), `pg_read_all_settings` (some setting values).
- CockroachDB: `VIEWACTIVITY` (other users' sessions), `VIEWCLUSTERSETTING` (cluster settings).

## Activity

Sessions, longest running first: id, user, application, state, wait, duration and the query. **Idle** and **SaveSlot's own** sessions are hidden by default. **Auto-refresh** re-reads every five seconds until paused or the tab is closed.

**Open in console** copies the query into a new console without running it. **Cancel query** stops the running statement; **End session** disconnects it. Both ask first, naming the session and user, and say when the connection is tagged production. They are refused on read-only profiles, and the session SaveSlot reads the list with cannot be ended. The query text of other sessions is never logged and never saved to history.

## Locks

The blocking chains as a tree, blockers first, with what each waiting session waits for. Cancel and end work as in Activity. A deadlock is shown once and marked.

## Server settings

Read-only. By default only settings changed from their default are listed. **Copy SET** opens a `SET CLUSTER SETTING` (CockroachDB) or `ALTER SYSTEM SET` (PostgreSQL) statement in a new console to edit and run there.

## Top statements

PostgreSQL needs `pg_stat_statements` loaded and created. If it is missing the view explains how to enable it (`shared_preload_libraries`, then `CREATE EXTENSION`); SaveSlot never does it for you. CockroachDB reads its statement statistics. Sort by total time, mean time, calls or rows. **Open in console** copies the normalised query; **Explain** opens `EXPLAIN (GENERIC_PLAN) …` for a parameterised PostgreSQL statement. Neither runs anything, and there is no reset.

## Roles

Each role with its attributes, connection limit, valid-until date and memberships. The effective privileges of a role on a table can be read through its memberships by the driver; the grants editor and the finished role dialog are not in this version yet.

## Maintenance

Right-click a table or materialized view and choose **Maintenance…**. Pick the scope (the table, its schema or the database) and the action, set the options, and read the exact statement. **Run** starts it as a background task (see Background tasks for its time and output; **Cancel** stops it); **Copy SQL** and **Open in console** leave it to you. Read-only connections refuse and production connections ask first.

| Engine | Actions |
|---|---|
| PostgreSQL | `VACUUM` (full, freeze, analyze, verbose, skip index cleanup), `ANALYZE`, `REINDEX` (concurrently), `REFRESH MATERIALIZED VIEW` (concurrently needs a unique index) |
| SQLite | `VACUUM`, `ANALYZE`, `REINDEX` |
| CockroachDB | `ANALYZE`, `SPLIT AT` (numbers stay numbers, anything else is a string the server types), `SCATTER` |

What they lock: `VACUUM FULL` rewrites the table under an exclusive lock (reads and writes wait, and it needs room for a second copy); `REINDEX` without `CONCURRENTLY` blocks writes to the table; a plain `REFRESH MATERIALIZED VIEW` blocks reads of the view. `VACUUM` and `REINDEX … CONCURRENTLY` cannot run in a transaction, so they run on a session of their own.

## CockroachDB backup, restore, export and import

Right-click a table and choose **Backup, restore, export, import…**. **Back up** and **Restore** work on the table, its database or the cluster; backups can have revision history, `AS OF SYSTEM TIME`, be added to the latest backup of a collection, and be encrypted with a passphrase. **Export** writes a table or a query to CSV or Parquet; **Import into** loads CSV, Avro or delimited files and takes the table offline while it runs. Backup, restore and import start as server jobs and open the jobs tab on them; export runs inline.

**Credentials in destinations** (`AWS_SECRET_ACCESS_KEY`, `CREDENTIALS`, `AZURE_ACCOUNT_KEY`, passwords in the URI, any parameter named like a secret, and the encryption passphrase) are shown as `***` in the preview, the history and messages, and are forgotten when the dialog closes. If the connection is lost while a job is being started, the job may exist: check the jobs tab. SaveSlot does not send it again.

## Passwords

When a password is set, SaveSlot computes a SCRAM-SHA-256 verifier itself and sends only that, so the password is not in the server's logs. It is never shown, logged or saved to history, and previews show `PASSWORD '***'`.

## Grants

Right-click a table, view or schema and choose **Grants…**. Each row is a role (`PUBLIC` first), each column a privilege; click a cell to cycle none → granted → granted with grant option. On PostgreSQL a text box takes column privileges (`alice: SELECT (id, name)`); on a schema a second box edits default privileges (`owner TABLES alice SELECT, INSERT`). The statements update as you click and **Execute** runs exactly that text in one transaction. Read-only connections cannot execute; production connections ask for confirmation.

The role form (Roles in the object dialog) takes a password. It is hashed locally; the preview and history show `PASSWORD '***'`. CockroachDB insecure clusters refuse passwords.

## More ways in

Maintenance… is also on schemas, indexes and the database (its scopes follow). In the administration tabs a filter box narrows the list, Activity has user and database buttons, a tab refreshes only while it is in front, and **Explain** on a top statement opens a console and runs Explain on it (a parameterised statement opens unrun, as a generic plan where the server has one). CockroachDB restores can **List backups** in a destination and pick one, and backups and restores take a KMS key as an alternative to a passphrase.
