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

- [ ] New crate `saveslot-transfer` per ADR-049: `RowSource` (driver stream, file reader) → `Batch { columns, rows }` → `RowSink` (driver loader, file writer); bounded channel between stages (default 4 batches of 5k rows).
- [ ] Progress (rows, bytes, rate) reported to the task board (`saveslot-core::tasks`); cancel between batches and inside long writes.
- [ ] Error policy: `Stop`, `SkipAndLog { max_errors }`, `WriteRejects { path }`; row-level errors carry the source line or row number.
- [ ] Compression wrappers: gzip and zstd on any file sink and source.
- [ ] `TypeMapper::map(source_dialect, source_type) -> TargetType` per dialect pair, text fallback, per-column overrides; the mapping table documented and snapshot-tested.
- [ ] Move the CSV/JSON/NDJSON writers from `saveslot-core::export` behind the sink trait and run the existing export task on the pipeline.

## Tests

- Unit: channel backpressure (a slow sink bounds memory), cancel at each stage, every error policy, gzip/zstd round trips.
- Snapshot: type mapping table for each dialect pair.
- Property: CSV write → read identity for arbitrary strings, including control characters, quotes and newlines.
- The existing export UI tests pass unchanged.

## Acceptance

Exporting a 10M-row table through the pipeline keeps RSS growth under 200 MB (benchmark, not in CI).
