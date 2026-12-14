# Phase 15r: CockroachDB backup, restore, export and import

| | |
|---|---|
| **Parent** | [Phase 15](phase-15-insight.md) §15.9 |
| **Depends on** | 15n (ADR, capabilities); 15a (S31); Phase 13 (jobs tab) |
| **Unblocks** | — |
| **Size** | M |

## Goal

Start CockroachDB's own backup, restore, export and import jobs from dialogs, follow them in the existing jobs tab, and never leak the cloud credentials typed into a destination (IO-8).

## Work

- [ ] **Dialogs** (backup and restore capability from the 15n ADR), on a database, a table, or the cluster:
  - `BACKUP`: what to back up, destination URI, `AS OF SYSTEM TIME`, revision history, incremental into an existing collection, encryption passphrase or KMS (options as S31 lists per major).
  - `RESTORE`: from a collection URI, chosen backup (listed with `SHOW BACKUPS IN` where available), what to restore, into which database, `new_db_name`, skip missing foreign keys and similar options.
  - `EXPORT` (or its successor where S31 found `EXPORT` deprecated) of a table or query to CSV or Parquet at a URI.
  - `IMPORT INTO` an existing table from CSV, Avro or delimited files at URIs, with the warning that the table is offline while it runs.
  - Each shows the SQL, runs it, and opens the jobs tab on the new job.
- [ ] **Secrets in URIs:** destinations are typed by the user. Query parameters that carry credentials (`AWS_SECRET_ACCESS_KEY`, `AUTH=specified` keys, `CREDENTIALS`, `AZURE_ACCOUNT_KEY`, and any parameter named like a secret, as `is_secret_name` does for parameters) and the encryption passphrase are masked in the preview, replaced by placeholders in history, kept out of logs and error messages, and not stored after the dialog closes.
- [ ] **Progress:** the jobs tab (`jobs_tab.rs`) shows the new job with fraction completed; pause, resume and cancel as today. The dialog's job id links to it.
- [ ] **Running:** these statements start jobs and commit on their own; they run outside a transaction through the runner (read-only profiles refuse, production profiles confirm). A connection lost while starting is ambiguous: the jobs list is read again and the user is told to check it, never retried.

## Tests

- Unit: masking every credential form in URIs, including encoded ones; history and log text for a statement with credentials contains none.
- Integration against a local CockroachDB with `nodelocal` storage: back up a `phase15_` table, drop it, restore it, compare rows; export to CSV and `IMPORT INTO` a second table, compare rows.
- UI: previewed text equals executed text apart from masked secrets; the jobs tab shows progress; read-only profiles refuse.

## Acceptance

Parent criterion 8: a `BACKUP` to `nodelocal` and a `RESTORE` round-trip a table, with progress in the jobs tab, and no credential from a destination URI appears in history or logs.

## Docs

`docs/user/administration.md`: CockroachDB backup, restore, export and import, and how credentials in destinations are handled.

## Status

Done: backup, restore, export and import-into builders (detached jobs), credential masking and scrubbing, the dialog, jobs-tab hand-off, nodelocal round-trip integration tests and the no-credential UI test. Not done: backup picker from SHOW BACKUPS, KMS options, Avro/delimited import round trip, jobs-tab link from the dialog's job id (the tab opens instead).
