# Phase 16k: Administration and the MySQL guide

| | |
|---|---|
| **Parent** | [Phase 16](phase-16-mysql-mariadb.md) §16.5 |
| **Depends on** | 16d; 16j for opening top statements in a plan; ADR-076 (administration views) |
| **Unblocks** | Phase 16 done |
| **Size** | L |

## Goal

The Phase 15 administration views (roles and grants, activity, locks, settings, top statements) work on MySQL and MariaDB, gated by the same capabilities and degrading the same way without privileges; and the user guide states what Tier 2 means for these engines.

## Work

- [ ] **Users and roles** (`ROLES`): users from `mysql.user` (user@host as the identity), roles (MySQL 8.0, MariaDB), `SHOW GRANTS`; the grants editor with `GRANT`/`REVOKE` previews through the runner. Passwords never shown, never in history; the user dialog uses the server's own hashing (`IDENTIFIED BY` sent only over the session).
- [ ] **Activity** (`ACTIVITY`, `CANCEL_SESSIONS`): `performance_schema.threads` (MySQL) or `information_schema.PROCESSLIST`; `KILL QUERY` and `KILL CONNECTION` with the existing confirmation; SaveSlot's own sessions marked.
- [ ] **Locks** (`LOCKS`): `performance_schema.data_lock_waits` (MySQL 8.0+), `information_schema.INNODB_LOCK_WAITS` (MariaDB), into the blocking tree.
- [ ] **Settings** (`SERVER_SETTINGS`): global and session variables with "changed from default" where the server reports it. Read-only.
- [ ] **Top statements** (`STATEMENT_STATS`): `performance_schema.events_statements_summary_by_digest`; when `performance_schema` is off, how to enable it.
- [ ] **Table maintenance** (`maintenance.rs` in the conformance suite): the actions the explorer offers on a table (`ANALYZE TABLE`, `OPTIMIZE TABLE`, `CHECK TABLE`, `REPAIR TABLE` where the engine has it), gated by a capability; found unowned when Phase 16b ran the suite and recorded as a skip until then.
- [ ] **Missing privileges** name the privilege (`PROCESS`, `SELECT` on `performance_schema`, `CONNECTION_ADMIN`/`SUPER`).
- [ ] **User guide** `docs/user/mysql-mariadb.md` completed: the Tier 2 feature list, versions, and every known difference and recorded gap from 16a–16k.

## Tests

- Integration on both engines: two orchestrated sessions, one blocking the other; activity lists both; the lock tree shows the blocker; killing it after confirmation unblocks the other. Grants round trip. A user without `PROCESS` sees the message.
- UI: read-only profiles refuse kill and grants; production profiles confirm.

## Acceptance

Parent criterion 5, activity half: the activity view kills a query with confirmation on both engines. All parent criteria green.

## Docs

`docs/user/administration.md`: MySQL and MariaDB privileges. `docs/user/mysql-mariadb.md` finished.
