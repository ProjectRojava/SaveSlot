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

## Passwords

When a password is set, SaveSlot computes a SCRAM-SHA-256 verifier itself and sends only that, so the password is not in the server's logs. It is never shown, logged or saved to history, and previews show `PASSWORD '***'`.
