# ADR-052: SQL scripts are split in chunks by a prefix-stable splitter and run on their own session with savepoints and no statement timeout

- **Status:** Accepted (Phase 13h).

## Context

RUN-7 runs a SQL file of any size against a connection. A 2 GB dump cannot be read into memory and split in one call, and the statement splitter (`saveslot-sql`, ADR-022) works on a whole `&str`. The script also needs an error policy, an optional single transaction and a reliable cancel. Some files contain things only psql understands.

## Decision

1. **Chunked splitting reuses the whole-text splitter.** `saveslot-core::script::ScriptSplitter` decodes UTF-8 incrementally, keeping a partial character between chunks, and skips a BOM. It splits its buffer with `split_dialect` and emits every statement except the last, which may still be growing. It then keeps the text from the end of the second-to-last statement. This is correct because splitting is *prefix-stable*: once a later statement has started, the statements before it cannot change. A property test checks that chunked and whole-text splitting give the same statements, for any chunk size, over strings, dollar quotes, nested comments, `BEGIN ATOMIC` bodies, psql meta commands and multi-byte characters across chunk boundaries. To keep re-splitting linear, the splitter runs only once the buffer has grown to twice its last split size (at least 256 KB). Invalid UTF-8 stops the script and names the byte offset.
2. **A reader thread feeds the session.** `saveslot-transfer::script::run_script` reads 1 MB chunks on its own thread and sends statements over a bounded channel of 64, so memory stays flat whatever the file size.
3. **One dedicated session, no statement timeout.** The script runs on a fresh session from the connection's profile with the statement-timeout option removed. A long migration statement should not stop halfway. Cancel is the task's Stop: a flag checked between statements, plus `cancel_until_idle` on the session.
4. **Error policy and transaction:**
   - **Stop** ends at the first failure.
   - **Continue** logs the failure and goes on.
   - **Single transaction** wraps the script in `BEGIN … COMMIT`. With Continue, each statement runs under the savepoint `saveslot_script`, so a failure undoes only that statement. With Stop, a failure rolls the whole script back.
   - A failed `COMMIT` is reported as an unknown outcome and never retried, as for apply.
   - Without a single transaction, a script that ends with an open transaction is rolled back, and the log says so.
5. **CockroachDB's `autocommit_before_ddl` is turned off for single-transaction scripts.** Since 25.1, CockroachDB commits an open transaction before DDL by default. A failing single-transaction script would then keep its `CREATE TABLE`. The runner sets `autocommit_before_ddl = false` on its session, ignoring the error on older servers that lack the setting. The same fault existed in the load path (ADR-049) used by import and copy: a failed load kept its `CREATE TABLE`, and a Replace kept its `DROP TABLE`, which could lose data. `saveslot-pg::load` now sets it too when the load runs DDL, with a conformance regression test.
6. **psql-only input is not emulated.**
   - psql meta commands (`\connect`, `\set`, …) are skipped and listed in the log.
   - `COPY … FROM stdin` with inline data fails with a message pointing to Restore (ADR-051), which runs `psql`.
7. **Guard rails are the session's and the dialog's.** A read-only connection refuses the script before anything runs. A production connection needs a confirmation in the dialog.

## Consequences

- Any size of file runs in bounded memory, with byte progress, on all three engines.
- Scripts that rely on psql variables or `COPY FROM stdin` must be restored with psql.
- `autocommit_before_ddl = false` makes a CockroachDB transaction with DDL atomic, at the cost of CockroachDB's usual warnings about schema changes in transactions.

## Measurements

Criterion 5 (`saveslot-transfer/tests/script_perf.rs`, ignored; Linux on WSL2, release build, SQLite file on disk, single transaction): a 2,048 MB file of 1,000-row `INSERT`s with quotes, semicolons and multi-byte text in its strings ran 36,133 statements in 27.2 s (75 MB/s). Progress was reported throughout, and resident memory grew by 28 MB.
