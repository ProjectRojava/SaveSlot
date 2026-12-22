# ADR-087: MySQL and MariaDB administration

Status: accepted (Phase 16k). Extends ADR-076 (administration views) and ADR-077 (maintenance) to the MySQL family.

## Context

The Phase 15 views were built on PostgreSQL's catalogs and its model of roles. MySQL and MariaDB differ from it and from each other: accounts are `user@host`, grants have their own grant option and wildcard rules, DDL and `GRANT` commit by themselves, and the lock and statement data live in different places.

## Decisions

**Sources.** Sessions come from `information_schema.PROCESSLIST` (both flavours, no `performance_schema` needed). Lock waits come from `performance_schema.data_lock_waits` (MySQL) and `information_schema.INNODB_LOCK_WAITS` (MariaDB): InnoDB locks only; metadata lock waits are left to the Activity view. Settings come from `SHOW GLOBAL/SESSION VARIABLES` with `performance_schema.variables_info` (MySQL) and `information_schema.SYSTEM_VARIABLES` (MariaDB). Top statements come from the digest table; a digest cannot be explained, so *Explain* refuses it.

**SaveSlot's own sessions** are marked from an in-process registry of connection ids. A `program_name` connect attribute was tried and dropped: `mysql_async` does not send attributes over TLS, and MariaDB keeps none without `performance_schema`.

**Capabilities.** A new capability, `ACCOUNTS_WITH_HOSTS`, says accounts and grants are MySQL's. `ROLES` is not set for the family, because it also drives owner and grant options of generated scripts, which do not apply. The Roles view and menu take either.

**Passwords.** The draft, the preview and the history hold `IDENTIFIED BY '***'`. The literal is put in just before the statement runs, quoted by the session's dialect (so `NO_BACKSLASH_ESCAPES` is followed), and scrubbed from errors, together with the cut-off quote of the statement a syntax error carries. Unlike PostgreSQL, the server does the hashing, so the password itself travels on the session; TLS rules (ADR-083) protect it. A new user needs a password.

**Grants.** Read from `information_schema.TABLE_PRIVILEGES` and `SCHEMA_PRIVILEGES`; `GRANT OPTION` is its own column. A database grant's name is a pattern, so `_` and `%` are escaped, except for accounts whose grant is already stored under the plain name (a `REVOKE` must repeat what was granted), and on MySQL with `partial_revokes`, which reads names literally. The editor says that statements take effect one at a time.

**Maintenance** is per table (`ANALYZE`, `OPTIMIZE`, `CHECK`, `REPAIR`). The server reports failure as a row (`Msg_type` = `error`) of a successful statement, so `saveslot_core::maintenance::server_report` turns it into a failed task.

## Consequences

- Column, routine and global privileges, `SHOW GRANTS` and metadata-lock waits are not shown (listed in `docs/user/mysql-mariadb.md`).
- A second SaveSlot process's sessions are not marked as its own.
