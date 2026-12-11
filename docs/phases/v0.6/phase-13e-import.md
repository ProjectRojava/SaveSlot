# Phase 13e: Import wizard and fast load (IO-4, IO-5)

| | |
|---|---|
| **Parent** | [Phase 13](phase-13-data-movement.md) §13.4 |
| **Depends on** | 13b, 13a (S17, S18) |
| **Unblocks** | 13f (load paths), 13j (generator loads through the importer) |
| **Size** | L |

## Goal

Load CSV, TSV, JSON, Excel and Parquet files into a new or existing table through a wizard that shows problems before anything is written, at the speed of each engine's fastest load path.

## Work

- [x] Readers: CSV/TSV (encoding detection with `chardetng` and BOM, delimiter and quote sniffing, header row, skip rows), JSON lines, JSON array, Excel (sheet picker), Parquet.
- [x] Wizard: source → target (existing table, or new table with an editable, previewed `CREATE TABLE`) → mapping (auto-match by normalised name, type inference over the first N rows with overrides, transforms: trim, empty → NULL, date pattern, boolean words) → options (error policy, batch size, commit every N rows or one transaction, truncate first with confirmation, disable triggers on PG with a warning).
- [x] Preview of the first 100 mapped rows with validation errors highlighted.
- [x] Load paths (ADR-049 §4): `COPY FROM STDIN (FORMAT csv)` where `Capabilities::COPY_FROM_STDIN` (PostgreSQL); multi-row `INSERT` of min(1,000, 65,535 / columns) rows otherwise (CockroachDB, S17); SQLite prepared `INSERT` in transactions. Guard rails: refused on read-only profiles, confirmation on production.
- [x] Runs as a background task; summary of rows loaded, rejected, duration and throughput.
- [x] User doc: `docs/user/importing.md` (named after the existing `exporting.md` rather than `import-export.md`).

## Notes

- The batch size is the pipeline's fixed 5,000 rows; the wizard offers "commit every N rows" instead, which is what changes the outcome of a failure (ADR-049 §9).
- Readers do not validate values against column types; the server's cast decides, and the wizard's preview flags values the client-side parsers reject (ADR-049 §9).
- Excel cannot tell an empty cell from an empty string; criterion 1 compares Excel with `NULLIF(…, '')`.
- The UI tests drive the wizard through its methods; the dialog has not been checked in a real window.

## Tests

- Unit and fuzz: CSV and JSON readers (quoted newlines, BOMs, ragged rows, invalid UTF-8).
- Integration: each load path on PG, CRDB (both majors in CI) and SQLite; a bad row under each error policy (rejected batches retried row by row under a savepoint, ADR-049 §5).
- Criterion 1: export → import → `EXCEPT` both ways is empty for each format with a reader.

## Acceptance

Criterion 1 passes on all three engines.
