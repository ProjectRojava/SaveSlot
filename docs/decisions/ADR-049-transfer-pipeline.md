# ADR-049: A `saveslot-transfer` crate streams rows between files and sessions; each engine loads by its fastest path

- **Status:** Accepted (Phase 13a). Spikes: [S17, S18](spikes.md).

## Context

Phase 13 moves data in every direction: table or query → file (export), file → table (import), session → session (cross-source copy), generator → table. Today there is one path: `saveslot-app::export` streams a `SessionHandle` into the CSV/JSON writers of `saveslot-core::export`, on GPUI's background executor. Phase 13 needs:

- **More formats**, two of them heavy. Excel (`rust_xlsxwriter`, `calamine`) adds about 2.3 MB; Parquet (`parquet` + `arrow`) adds 8.8 MB stripped (S18). `saveslot-core` is meant to stay light and free of I/O.
- **Loaders.** PostgreSQL loads fastest with `COPY FROM STDIN` (635k rows/s against 271k for 1,000-row INSERTs, S17).
  CockroachDB refuses `COPY` through the extended protocol that `tokio-postgres` uses, and `tokio-postgres` has no other. Through the simple protocol, COPY on CockroachDB is only 1.3–1.7× a 1,000-row INSERT. SQLite has no COPY.
- **One discipline for every direction:** bounded memory, progress, cancel, an error policy. `saveslot-app` may not own a runtime or depend on `tokio`; format work is blocking file I/O, which must not run inside async code.

## Decision

1. **New crate `saveslot-transfer`** → `saveslot-pg`, `saveslot-core`, `saveslot-model`; used by `saveslot-app` only. It owns:
   - format readers and writers over `std::io::Read` / `Write`;
   - the compression wrappers;
   - the pipeline that connects them to sessions.
   It has no GPUI and no `tokio` dependency: the futures it awaits are `SessionHandle`'s (executor-agnostic, ADR-003). `check-deps.sh` enforces both.
   The CSV, JSON and NDJSON writers move from `saveslot-core::export` into it (13b). Core keeps what is pure SQL or type logic:
   - the load statements per dialect (`COPY` text, multi-row `INSERT` with `$n::text::<type>`, upsert);
   - the type mapping between dialects (`TypeMapper`), which 13f's DDL preview and Phase 14 also need.
2. **Batches of text cells.** A stage hands `Batch { columns, rows }` to the next. `columns` is shared and `rows` are the driver's text cells (ADR-003), default 5,000 rows per batch.
   Writers that need types (Excel, Parquet, typed JSON) parse cells with `saveslot-core::value`. Readers produce text cells, which the server casts on load, as edits do.
3. **Two halves joined by a bounded channel.**
   - The session half is an async task on GPUI's background executor, awaiting `SessionHandle` futures.
   - The file half runs on a dedicated OS thread, so blocking reads, writes and compression never sit in async code.
   - A bounded channel of 4 batches joins them. A slow side stops the other, so memory is bounded by about 4 batches plus one writer buffer, whatever the row count.
   - Session-to-session copies use two async halves joined the same way.
4. **Loaders by capability, not by engine** (ADR-017). A new `Capabilities::COPY_FROM_STDIN` selects the path:
   - **PostgreSQL:** `COPY … FROM STDIN (FORMAT csv)` through `tokio-postgres` `copy_in`, fed CSV written by SaveSlot.
   - **CockroachDB and any engine without the capability:** multi-row `INSERT` of min(1,000, 65,535 / columns) rows per statement (the bind-parameter limit).
   - **SQLite:** a prepared single-row `INSERT` reused inside the transaction, its fastest path.

   A simple-protocol COPY for CockroachDB is not built: it would need a second protocol client (TLS, SCRAM, proxies, SSH tunnels) for a 1.3–1.7× gain. Revisit if `tokio-postgres` gains a simple-protocol `copy_in`.
5. **Transactions and errors.** Loads run in one transaction by default, or commit every N rows if the user chooses.
   - CockroachDB keeps `copy_from_atomic_enabled` at its default. If it is off, a failed COPY leaves earlier batches committed (S17).
   - Error policy: `Stop` (default), `SkipAndLog { max_errors }`, `WriteRejects { path }`.
   - Readers reject what they can see: bad encoding, wrong column count, unparsable values for the mapped type.
   - A batch the server rejects is retried row by row under a savepoint, so the bad rows are found, logged or written out, and the rest load.
   - With `Stop`, the transaction rolls back.
   - Every error carries the source file line or row number.
   - Read-only profiles are refused before `BEGIN`, and production profiles ask first: the guard rails of edits apply.
6. **Progress and cancel.**
   - Each pipeline is a task on the task board (`saveslot-core::tasks`), reporting rows, bytes and rate through atomics, as export does today.
   - Cancel is checked between batches and inside long writes. Sessions are cancelled with `cancel_until_idle`, and a partial output file is removed (the `.partial` rule of exports).
7. **Formats.**
   - Excel writes through `rust_xlsxwriter`'s constant-memory worksheet (6 MB at 1M rows, S18) and reads through `calamine`'s streaming cells reader, never the whole-sheet range.
   - Parquet sits behind a `parquet` feature of `saveslot-transfer`, enabled by default in `saveslot-app`, so a slimmer build can leave it out.
   - gzip uses `flate2`, zstd the `zstd` crate. Both wrap any file reader or writer.
8. **Export format details (amendment, Phase 13c).**
   - Every text writer renders rows with the same functions as Copy as (`saveslot-core::extract`), so a file and the clipboard never disagree.
   - Excel: numbers, booleans, dates and timestamps become typed cells. A number with more than 15 significant digits, a date outside 1900–9999, `infinity` and `timestamptz` stay text, so nothing is rounded or shifted. Past 1,048,576 rows the export continues on a new sheet with the header repeated, rather than failing or dropping rows. A value over Excel's 32,767-character cell limit stops the export with its row and column.
   - Parquet: booleans, integers, floats, dates, timestamps (`timestamptz` as UTC) and binary keep their types; `numeric` stays a string, because Parquet's decimal needs one precision and scale per column and `numeric` has none. A value that does not fit its column (`infinity`, text in a SQLite `INTEGER` column) stops the export with its row and column. One row group per batch keeps memory at one batch.
   - SQL: statements are written in the chosen target dialect. `UPDATE` and upsert match on the table's row identity (ADR-009), read on the export's own session. Upsert is `INSERT … ON CONFLICT … DO UPDATE` on PostgreSQL, `UPSERT` on CockroachDB and `INSERT OR REPLACE` on SQLite; the SQLite file starts with a comment on its delete-and-insert semantics. SQLite blobs (shown as `\x…` hex) are written as `X'…'`.
   - Clipboard exports are capped at 8 MB; larger results must go to a file.
9. **Load details (amendment, Phase 13e).**
   - The session runs the whole load: `SessionHandle::load(LoadSpec)` returns a `Loader` that takes batches and a final `finish` (commit); dropping it rolls back. The start (`BEGIN`, the `CREATE TABLE` of a new table, truncate, triggers off) runs before the first batch, so a refused `CREATE TABLE` fails the import before any file is read past its preview.
   - Every batch runs under `SAVEPOINT saveslot_batch`. On a server error the savepoint is rolled back and the batch is loaded again row by row, each under `SAVEPOINT saveslot_row`, so one bad row never aborts the transaction (PostgreSQL would refuse every later statement). With `Stop` the retry ends at the first bad row. SQLite needs no savepoints: a failed statement undoes only itself.
   - `commit_every` is `COMMIT; BEGIN` between batches. Turning triggers off (`ALTER TABLE … DISABLE TRIGGER ALL`, gated by a new `Capabilities::DISABLE_TRIGGERS`, PostgreSQL only) is refused together with `commit_every`: a failure between commits would leave the triggers off.
   - Readers do not check values against the column types (§5 said they would): the server's cast is the one that counts, and a second parser would disagree with it at the edges. The wizard's preview checks the first 100 mapped rows with `saveslot-core::value`'s parsers instead, as a hint.
   - SQLite has no casts, so its value expressions convert the two cases where the text form would be stored wrongly: a declared `BOOL…` column maps `true`/`t`/`false`/`f` to 1/0, and a declared `BLOB` column turns `\x…` hex into bytes with `unhex`. Everything else is stored as given (flexible typing).
   - Excel cannot tell an empty cell from an empty string, so both read as an empty string; the round-trip test compares Excel with `NULLIF(…, '')` and the user doc says so.
   - The batch size stays at the pipeline's 5,000 rows; the wizard offers the commit interval rather than a batch size, which only changed how often a failed batch is retried.

## Consequences

- Loading into CockroachDB runs at INSERT speed: 117–160k rows/s on one local node (S17), against 635k rows/s for COPY on PostgreSQL. Acceptance criterion 2 measures throughput on the PostgreSQL side only, so it is unaffected.
- The `zstd` crate builds the C zstd library on every platform (S18). The release builds already compile C code (`ring`, SQLite), so no new toolchain is needed.
- Moving the writers out of core is a refactor with no visible change. The existing export UI tests guard it.
- Retrying a rejected batch row by row is slow when many rows are bad. `max_errors` bounds it, and the summary says how many rows were retried.
