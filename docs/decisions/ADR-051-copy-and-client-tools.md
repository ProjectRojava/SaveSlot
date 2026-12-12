# ADR-051: Cross-source copy loads through the import path; dump and restore drive the PostgreSQL client tools with a temporary pgpass file

- **Status:** Accepted (Phases 13f and 13g).

## Context

IO-6 copies tables and query results between any two connections, creating the target with mapped types (SC-12: or only its structure). IO-7 drives `pg_dump`, `pg_restore` and `psql` from the UI, and backs up and restores SQLite files. Both reuse ADR-049's pipeline and load path. Some decisions were left open:

- where the target's DDL runs relative to the load;
- what happens to indexes and foreign keys;
- how two connections fit when both ends are on the same server;
- how the client tools get the password without exposing it;
- how a proxied connection reaches the tools.

## Decision

### Copy (13f)

1. **One plan, built in core.** `saveslot-core::table_copy` maps the columns (`type_map`, with per-column overrides) and builds the statements: `DROP TABLE IF EXISTS` for Replace, then `CREATE TABLE` with NOT NULL and the primary key, then indexes and foreign keys. The dialog shows the plan as its preview, and the copy runs exactly what was shown.
2. **The DDL runs inside the load's transaction.** `LoadSpec` replaces `create_sql` with `setup_sql`, which runs after `BEGIN`, and `finish_sql`, which runs before `COMMIT` after triggers are turned back on. A failed or cancelled copy therefore leaves no half-made table. Indexes are created in `finish_sql`, after the rows, because building them once is faster than maintaining them row by row.
3. **What is not copied is listed, never silently dropped.** These indexes are left out of the plan and listed under "Not copied":
   - partial indexes;
   - expression indexes;
   - indexes other than b-tree (SQLite's are always b-tree).
4. **Foreign keys run last, outside the transaction, one by one.** On PostgreSQL and CockroachDB they are `ALTER TABLE … ADD CONSTRAINT`, run after every table of the copy is committed, so tables may come in any order. A failure, for example a referenced table that was not copied, becomes a note in the summary and does not fail the copy. SQLite cannot add a constraint later, so there they are part of `CREATE TABLE`.
5. **Two sessions per copy.** A session actor runs one command at a time, so the source stream and the target load can never share one, even on the same connection. The copy opens a fresh session for each end. The stream's two-batch channel keeps the source reading while the target loads.
6. **Guard rails are the target's.**
   - A read-only target is refused before any probing.
   - A production target needs a confirmation.
   - Replace needs a confirmation.
   - Structure only cannot be combined with Append.
7. **Drag and drop is within the tree.** A window shows one connection, so a table can be dropped onto a schema of the same tree. The dialog's target picker lists every saved connection and replaces "drop onto another connection".

### Dump and restore (13g)

8. **Pure decisions in core, processes in the driver.** `saveslot-core::pg_tools` holds:
   - the search order (configured folder → `PATH` → known install locations);
   - version parsing;
   - the tool choice;
   - every argument list;
   - the environment mapping;
   - the pgpass line;
   - `pg_restore --list` parsing and the `-L` file.

   `saveslot-pg::tools` finds the files, runs `--version` and the tool itself on the driver runtime (`tokio::process`), and streams standard error line by line. The app only shows the result.
9. **Tool choice.** Use the newest tool whose major version is at least the server's: `pg_dump` refuses newer servers. If there is none, use the newest found, show a warning naming both versions, and run only after the user confirms (acceptance criterion 4).
10. **The password goes into a temporary pgpass file only.**
    - It is never an argument, which other users can read in `/proc/<pid>/cmdline` and `ps`.
    - It is never `PGPASSWORD`, which the same user's processes can read in `/proc/<pid>/environ` and which libpq documents as discouraged.
    - It is written to a `0600` temporary file named by `PGPASSFILE` as `*:*:*:*:<escaped>`. The file is deleted when the process ends, including on failure or kill.
    - Conflicting `PG*` variables inherited from SaveSlot's own environment are cleared.
    - `--no-password` stops a tool from ever waiting on a prompt.
    - The conformance test reads `/proc/<pid>/cmdline` and `environ` of the running `pg_dump` (acceptance criterion 7).
11. **TLS and proxies.**
    - TLS settings travel as `PGSSLMODE`, `PGSSLROOTCERT`, `PGSSLCERT` and `PGSSLKEY`.
    - A SOCKS5 or HTTP CONNECT profile gets a local forwarder. The driver listens on `127.0.0.1:<random>`, tunnels each accepted connection through `saveslot-net`, and gives the tool `PGHOSTADDR=127.0.0.1` with the forwarder's port. Because `--host` stays the real name, `verify-full` still checks the right certificate.
    - SaveSlot has no SSH tunnels, so the phase's "SSH" item maps to these proxies.
12. **Selected-items restore** writes the `pg_restore --list` output back with every unselected line commented out. The result goes to a private temporary file passed as `--use-list` and deleted after the run. With every item selected, no list is passed.
13. **CockroachDB is excluded.** It has no `PG_CLIENT_TOOLS` capability: `pg_dump` cannot read its catalogs, and it has its own `BACKUP`. The menu entries are hidden there.
14. **SQLite.**
    - **Backup** uses the online backup API (`rusqlite` feature `backup`), 256 pages per step with progress and cancel. It never overwrites a file, and a stopped backup removes its partial file.
    - **Restore** attaches the backup and copies it in one `BEGIN IMMEDIATE` transaction with `defer_foreign_keys`:
      - each backup table replaces the rows of the table of the same name, created if missing;
      - missing indexes, views and triggers are created;
      - tables only in the target are kept;
      - a missing virtual table (FTS, R*Tree) is created first, so its shadow tables exist and are filled like any table.

      Any error rolls everything back. A restore needs a confirmation, and a read-only connection refuses it.

## Amendment (2026-12-12): restoring into servers older than 17

`pg_dump` and `pg_restore` 17 and newer put `SET transaction_timeout = 0;` at the start of everything they send. PostgreSQL 16 and older reject it, so with `--exit-on-error` or `--single-transaction` nothing restores. No option turns it off, and the newest tool is the one decision 9 picks.

For a server older than 17:

- **Archives:** `pg_restore -f -` writes the SQL (same options and `-L` list) and SaveSlot streams it into `psql -f -` with `ON_ERROR_STOP`. A `pg_restore` older than 17, and servers of 17 and newer, keep connecting directly.
- **Plain SQL files:** SaveSlot reads the file and streams it into `psql` the same way. `\ir` in such a file resolves against SaveSlot's working directory; dumps do not use it.
- **The filter** drops that exact line, and only in the preamble of the script (and of each `\connect`), never from data or function bodies.
- **Atomicity:** with a single transaction SaveSlot writes `BEGIN`, and `COMMIT` only after the whole script arrived and `pg_restore` exited successfully. A failed source kills `psql` before its input closes, so a partial script is never committed.
- **Cost:** no parallel jobs on these servers, and `psql` is required.

Rejected: running without a transaction and ignoring the one error (a failed restore would leave partial data), and requiring the client tools of the server's own major (a user with only the current tools could not restore).

## Consequences

- Copy results match an import's guarantees (one transaction, the same error policy and the same fastest load path), and the preview shows exactly what will run.
- Foreign keys can fail after the data is committed. The user is told which ones and why, and can add them by hand.
- Dump and restore depend on client tools the user installs. SaveSlot finds the common installs, and the Advanced setting covers the rest. CI installs the PGDG client 18, which can dump every supported server.
- The tools' output is kept in the task log, at most 5,000 lines with the newest kept.

## Measurements

The ignored benchmark `crates/saveslot-transfer/tests/copy_perf.rs` copied 10 million rows of `(id int primary key, name text, amount numeric(10,2), flag boolean, at timestamptz)` on a WSL2 laptop:

| Copy | Time | Rows/s | RSS growth |
|---|---|---|---|
| PostgreSQL → SQLite | 5.1 s | 1.96 M | +13 MB |
| SQLite → CockroachDB | 39.7 s | 252 k | +10 MB |

On the PostgreSQL side, SaveSlot reads the 10 million rows in 5.7 s, against 3.0 s for `psql \copy … TO` (1.9×). Acceptance criterion 2 is met: under 200 MB of growth, and within 2× of `psql \copy`.
