# ADR-077: Maintenance actions and CockroachDB backup jobs

Status: accepted (Phase 15q–15r)

## Decisions

1. **Statements are pure and shared.** `saveslot_core::maintenance` writes `VACUUM`, `ANALYZE`, `REINDEX`, `REFRESH MATERIALIZED VIEW`, `SPLIT AT` and `SCATTER` from a target, an action and options, per engine and PostgreSQL major version (`INDEX_CLEANUP` 12+, `PARALLEL` 13+, `REINDEX CONCURRENTLY` 12+). The dialog previews that text and the task runs that text; nothing is rewritten between. `REFRESH … CONCURRENTLY` is refused, with the reason, unless the view has a unique index (read from the server when the dialog opens).
2. **Maintenance runs as a background task on a session of its own, in autocommit**, so `VACUUM` and `REINDEX … CONCURRENTLY` work and the statement timeout does not cut them off. Cancel uses `cancel_until_idle`; `VERBOSE` output and notices go to the task log. The statement is appended to the history at start with outcome `unknown` (the task finishes later). Read-only profiles refuse; production profiles need the confirmation. `VACUUM FULL` and non-concurrent `REINDEX` show a lock warning.
3. **Capabilities** `MAINTENANCE` (all three engines) and `BACKUP_RESTORE` (CockroachDB) gate the menu entries; which actions an engine offers is decided in `maintenance::offered`.
4. **CockroachDB jobs are started `DETACHED`** (`BACKUP`, `RESTORE`, `IMPORT INTO`): the statement returns the job id at once and the existing jobs tab shows progress, pause and cancel. `EXPORT` has no detached form and runs inline (CockroachDB notes it may be replaced by changefeeds; S31 found it working). Statement builders (`saveslot_schema::cockroach_jobs`) return `run` (what is sent) and `shown` (what may be displayed, stored or logged).
5. **Credentials.** `mask_uri` masks the password of `user:password@host` and the value of every query parameter named like a secret (`is_secret_name`, plus `*_KEY`, `account_key`, `access_key`, `sas`, `auth_token`; percent-encoded names included). The encryption passphrase is masked in `shown`. Previews, history, error messages and logs use `shown` or `scrub`, which masks every `scheme://` URI and `encryption_passphrase = '…'` in free text. The dialog's inputs are dropped when it closes.
6. **Ambiguous start.** If the connection is lost while a job statement is sent, the job may exist: the dialog says so and opens the jobs tab. It never resends.

## Consequences

- The conformance suite runs every offered maintenance action on SQLite, PostgreSQL and CockroachDB, and a backup/restore and export/import round trip on CockroachDB with `nodelocal` storage.
- The history's `unknown` outcome for maintenance and job starts is the honest state at the time of writing; it is not updated when the task ends.
