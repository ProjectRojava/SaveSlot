# Phase 13b: Pipeline core (`saveslot-transfer`)

| | |
|---|---|
| **Parent** | [Phase 13](phase-13-data-movement.md) §13.2 |
| **Depends on** | 13a (ADR-049) |
| **Unblocks** | 13c, 13e, 13f, 13j |
| **Size** | L |

## Goal

One streaming pipeline moves rows from any source to any sink with bounded memory, progress, cancellation and an error policy. Today's export (CSV, JSON, NDJSON) moves onto it with no visible change.

## Work

- [x] New crate `saveslot-transfer` per ADR-049: `RowSource` (driver stream, file reader) → `Batch { columns, rows }` → `RowSink` (driver loader, file writer); bounded channel between stages (default 4 batches of 5k rows).
- [x] Progress (rows, bytes, rate) reported to the task board (`saveslot-core::tasks`); cancel between batches and inside long writes.
- [x] Error policy: `Stop`, `SkipAndLog { max_errors }`, `WriteRejects { path }`; row-level errors carry the source line or row number.
- [x] Compression wrappers: gzip and zstd on any file sink and source.
- [x] `TypeMapper::map(source_dialect, source_type) -> TargetType` per dialect pair, text fallback, per-column overrides; the mapping table documented and snapshot-tested.
- [x] Move the CSV/JSON/NDJSON writers from `saveslot-core::export` behind the sink trait and run the existing export task on the pipeline.

## Tests

- Unit: channel backpressure (a slow sink bounds memory), cancel at each stage, every error policy, gzip/zstd round trips.
- Snapshot: type mapping table for each dialect pair.
- Property: CSV write → read identity for arbitrary strings, including control characters, quotes and newlines.
- The existing export UI tests pass unchanged.

## Acceptance

Exporting a 10M-row table through the pipeline keeps RSS growth under 200 MB (benchmark, not in CI).

## Implementation notes

- **Crate** `saveslot-transfer` (→ `saveslot-pg`, `saveslot-core`; no GPUI, no `tokio`, enforced by `check-deps.sh`):
  - `format`: the CSV, JSON and NDJSON writers moved from `saveslot-core::export`, and a new streaming CSV reader. The reader works on bytes, handles quoted newlines, CRLF/LF/CR line ends and a BOM, and applies the writer's NULL rules. A malformed record becomes a `RowError` with its line and raw text, and reading continues.
  - `compress`: `CompressWriter` (gzip via `flate2`, zstd level 3) and `decompress` (multi-member gzip).
  - `policy`: `ErrorPolicy` (`Stop`, `SkipAndLog { max_errors }`, `WriteRejects { path }`) applied by `Rejects`. It keeps the first 100 errors for the summary; the rejects file gets each bad record as read, one per line.
  - `pipeline`: `FileSink` runs the format writer on its own thread behind a bounded `futures-channel` queue of 4 batches, and the caller awaits the session side. `export_stream` drives a `RowSource` (implemented for `saveslot_pg::RowStream`) into it.
- **Batches.** The plan's `Batch { columns, rows }` is a message stream: the columns are sent once, then batches of text-cell rows, so the column list is not repeated per batch.
- **Progress, cancel and abort.**
  - Rows are counted on the writer thread after each batch is written (`Control::rows`), and the app's ticker publishes them as before.
  - Cancel is checked before each source read and each write.
  - On any failure or cancel, `export_stream` aborts the sink and waits until the thread has dropped the output, so the `.partial` file is gone before it returns.
- **`saveslot-core::type_map`.**
  - `map_type` / `map_column` normalise each engine's spelling (`character varying(20)`, `DECIMAL(10,2)`, `_int4`, `STRING[]`, SQLite affinity) to a neutral type, then render it for the target with a `Fidelity` (`Exact`, `Approximate`, `Chosen`).
  - SQLite → SQLite keeps the declared type. SQLite `INTEGER` and `REAL` are 64-bit, and CockroachDB's `INT` is `INT8`.
  - The table in `docs/type-mapping.md` is the snapshot. A test compares it with the code; `SAVESLOT_BLESS=1` regenerates it.
- **The app's export task** (`saveslot-app::export::run_export`) now runs `FileSink` + `export_stream` with `ExportSink::commit` as the commit step. Its behaviour and messages are unchanged, except that a failed final rename reads "write failed: …".
- **Tests:**
  - 26 unit tests: writers, reader, policy, compression, and pipeline backpressure, cancel, write failure, source failure, compressed output.
  - The CSV write → read identity property test now uses the real reader.
  - `tests/export.rs` on SQLite, PostgreSQL and CockroachDB: export into gzip and zstd files and read back; cancelling a running statement leaves no file.
  - The 10M-row benchmark moved to `saveslot-transfer/tests/export_perf.rs` and now runs through the pipeline; the nightly job follows it.
- **Acceptance (measured, not in CI):** 10M rows × 5 columns to CSV through the pipeline, release build, local Docker servers on a Ryzen 9 7950X (WSL2). PostgreSQL 18: 622 MB in 7.0 s, RSS 7 → 11 MB (+4 MB). CockroachDB v26.4: 632 MB in 7.0 s, RSS 10 → 11 MB (+2 MB).
