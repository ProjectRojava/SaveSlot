# Phase 13: v0.6 "Move": import, export, data movement

| | |
|---|---|
| **Milestone** | v0.6.0 |
| **Depends on** | Phase 12 (typed values, extractor trait), Phase 9 (task system) |
| **Unblocks** | Phase 14 |
| **Size** | L |
| **Roadmap refs** | [§6.6 Background tasks](../../roadmap.md#66-background-task-system), [§7.10 IO](../../roadmap.md#710-import-export-and-data-movement-io), [§8 Security](../../roadmap.md#8-security-privacy-and-safety) |
| **Feature IDs** | IO-1–IO-7; GR-16; NAV-4; RUN-7; SC-12 |

## Goal

Data moves in and out of SaveSlot in every common format, between any two supported engines, at the speed of the wire, with constant memory. Users can write their own export formats as sandboxed templates, drive `pg_dump`/`pg_restore` and friends from a real UI, run huge SQL files, search for a value across a whole schema, and generate realistic test data.

## In scope

- `saveslot-transfer` crate: `Extractor` (writers), `Loader` (readers), `TypeMapper`, `Pipeline` (reader → mapper → writer with backpressure)
- Export formats and template extractors
- Import wizard and fast load paths
- Cross-source copy (tables and query results), copy structure
- Dump/restore through native tools
- Run SQL file (streamed)
- Full-text data search
- Test data generator

## Out of scope

- CockroachDB `BACKUP`/`RESTORE`/`IMPORT INTO` job UI (IO-8, Phase 15)
- DDL export with dependency ordering (IO-9, Phase 14 needs the SQL generator)
- Scheduled/recurring transfers (after v0.10)

## Work breakdown

### 13.1 Decisions and spikes

- [ ] **ADR: template engine for extractors.** MiniJinja in sandboxed mode (no file/network access, fuel/instruction limit, output size limit). Define the template context (stable API from v0.10): `columns[] {name, type, category, nullable}`, `rows` (streamed iterator), `row.values[]`, helpers `quote_ident`, `quote_literal(dialect)`, `json`, `csv_escape`, `xml_escape`, `md_escape`, `format_number`, `format_date`, plus `header`/`row`/`footer` so templates stream instead of buffering (macros, not blocks: ADR-050).
- [ ] **Spike S17: COPY on CockroachDB.** `tokio-postgres` `copy_in` with text and CSV formats against both CRDB majors; measure throughput vs batched `INSERT`. Record limits (CRDB COPY transaction size, atomic vs non-atomic COPY setting).
- [ ] **Spike S18: Excel and Parquet.** `calamine` read (xlsx/xls/ods, dates, merged headers), `rust_xlsxwriter` streaming write (constant-memory mode), `parquet`/`arrow` write and read with dictionary encoding. Measure binary size; put Parquet behind a default-on feature.

### 13.2 Pipeline core (`saveslot-transfer`)

- [ ] `RowSource` (driver stream, file reader) → `Batch { columns, rows: Vec<Box<[Cell]>> }` → `RowSink` (driver loader, file writer). Bounded channel between stages (default 4 batches of 5k rows); progress reported to the `TaskHandle`.
- [ ] `TypeMapper::map(source_dialect, source_type) -> TargetType` per dialect pair, with a fallback to text; user overrides per column; mapping table documented and snapshot-tested.
- [ ] Error policy: `Stop`, `SkipAndLog { max_errors }`, `WriteRejects { path }`; row-level errors carry source line/row number.
- [ ] Compression wrappers: gzip and zstd on any file sink/source.

### 13.3 Export (IO-1–IO-3)

- [ ] Built-in extractors: CSV (RFC 4180, delimiter, quote, escape, header, NULL text, line ending, BOM), TSV, JSON array, JSON lines, XML (row/column element names configurable), HTML table, Markdown, Excel (one sheet per export, typed cells), SQL `INSERT` (multi-row batch size, include column list, dialect of target), SQL `UPDATE` (by identity), SQL `MERGE`/`UPSERT` (dialect-specific: PG `INSERT … ON CONFLICT`, CRDB `UPSERT`, SQLite `INSERT OR REPLACE` with a warning about semantics), Parquet.
- [ ] Export dialog: source (table, query, result tab, multiple selected tables), format, options per format, destination (file, folder with one file per table, clipboard for small results), compression, open folder when done.
- [ ] Template extractors (IO-2): `extractors/` folder in the config dir; editor tab with live preview on the current result; shipped examples (Markdown with alignment, PHP array, Python list of dicts, `COPY` text format, Confluence table). Errors point to template line.
- [ ] All extractors usable from Copy as (Phase 12 menu lists template extractors too).

### 13.4 Import (IO-4, IO-5)

- [ ] Wizard step 1, source: file(s) (CSV/TSV/JSON lines/JSON array/Excel/Parquet), encoding detection (`chardetng` + BOM), delimiter/quote sniffing, header row, skip rows, sheet picker.
- [ ] Step 2, target: existing table, or new table (name, schema) with generated `CREATE TABLE` (editable, previewed).
- [ ] Step 3, mapping: source column → target column (auto-match by normalized name), type inference over the first N rows (configurable) with per-column override, transforms (trim, empty → NULL, date format pattern, boolean words).
- [ ] Step 4, options: error policy, batch size, commit every N rows or single transaction, truncate target first (confirmation, guard rails apply), disable triggers (PG, requires privileges; warning).
- [ ] Preview of the first 100 mapped rows with validation errors highlighted.
- [ ] ~~Load paths: PG/CRDB `COPY FROM STDIN (FORMAT csv)` with SaveSlot-produced CSV~~ Amended in 13a (S17, ADR-049): PostgreSQL loads with `COPY FROM STDIN (FORMAT csv)`; CockroachDB refuses COPY through the extended protocol and loads with multi-row `INSERT`; SQLite prepared `INSERT` in transactions.
- [ ] Runs as a background task; result summary (rows loaded, rejected, duration, throughput).

### 13.5 Cross-source copy (IO-6, SC-12)

- [ ] Drag a table (or multiple) from the explorer onto another data source/schema node, or "Copy to…" from a result tab.
- [ ] Dialog: target name, create vs append vs replace, mapped `CREATE TABLE` preview (columns, PK; indexes and FKs optional), type mapping overrides, error policy.
- [ ] Copy structure only (SC-12) uses the same mapping and DDL preview without data.
- [ ] Streams through the pipeline with the target's fastest load path; constant memory.

### 13.6 Dump and restore (IO-7)

- [ ] Tool discovery: configured path → `PATH` → common install locations (Postgres.app, Homebrew, EDB installer, `/usr/lib/postgresql/*/bin`); version detection (`--version`); pick the newest compatible with the server major; warn when the tool is older than the server.
- [ ] `pg_dump` UI: format (plain, custom, directory, tar), schemas/tables include/exclude, data-only/schema-only, `--no-owner`, `--no-privileges`, jobs (directory format), compression, extra args field.
- [ ] `pg_restore`/`psql -f` UI: target database, clean/if-exists, single transaction, jobs, list contents (`pg_restore -l`) with item selection.
- [ ] SQLite: backup to file via the online backup API; restore by attaching and copying (with confirmation).
- [ ] Execution: `tokio::process` on the driver runtime; password via `PGPASSWORD` env or a temporary `0600` pgpass file deleted afterward; SSH tunnel and TLS settings translated to tool flags/env (`PGSSLMODE`, `PGSSLROOTCERT`, …); live stderr log in the task; exit code mapped to success/failure.

### 13.7 Run SQL file (RUN-7)

- [ ] "Run SQL script…" on a data source: pick a file (any size), stream it through the parser's statement splitter in chunks (no full-file load), execute sequentially on a dedicated session; progress by bytes; error policy (stop / continue and log); optional single transaction.

### 13.8 Full-text data search (NAV-4)

- [ ] Dialog: search text, mode (contains, exact, regex where supported), scope (data sources, schemas, tables), column type filter (text-like only by default; include numeric/uuid/json as opt-in), case sensitivity, max matches per table.
- [ ] Query generation per dialect (`ILIKE` / `~*` on PG, `LIKE` with `COLLATE NOCASE` on SQLite, casts for non-text when opted in); tables searched in parallel up to the session pool limit; respects statement timeout.
- [ ] Results tool window: table → matching rows (preview) → open table filtered to the row.

### 13.9 Test data generator (GR-16)

- [ ] Per-column generator from type and name heuristics: sequence, random range, from list, regex-like pattern, `fake` crate generators (names, emails, addresses, lorem, dates in range), NULL ratio, unique flag.
- [ ] FK-aware: sample existing referenced keys; optional generation order across related tables (topological by FKs).
- [ ] Preview 20 rows; generate N rows through the import pipeline (guard rails apply on production tags; generator disabled on read-only).

## Acceptance criteria

1. Round-trip for each format that has a reader (CSV, TSV, JSON lines, JSON array, Excel, Parquet): export the type fixture table → import into a new table → `EXCEPT` both ways returns zero rows (types mapped to themselves).
2. Copy 10M rows PG → SQLite and SQLite → CRDB with flat memory (< 200 MB RSS growth) and throughput within 2× of `psql \copy` for the PG side.
3. A template extractor producing a Python list of dicts exports a 1M-row result streaming (memory flat).
4. `pg_dump` older than the server is detected and the user is warned before running; a custom-format dump restores with selected items only.
5. Running a 2 GB SQL file shows progress and finishes with flat memory.
6. Full-text search for an email across 500 tables returns hits with previews, cancelable at any point.
7. No password appears in process arguments during dump/restore (verified via `/proc/<pid>/cmdline` in an integration test on Linux).

## Testing

- Unit: format writers (snapshots), CSV/JSON readers (edge cases: quoted newlines, BOMs, ragged rows), type mapping tables, template sandbox (attempted escapes fail).
- Integration: per-engine load paths, COPY on CRDB versions, cross-engine copy matrix (3×3 with SQLite/PG/CRDB), dump/restore with installed PG client tools in CI.
- Property: CSV write→read identity for arbitrary strings including control characters.
- Fuzz: CSV and JSON readers.

## Subphases

This phase is too large for one change. It is implemented as the subphases below; each has its own checklist, tests and acceptance. The criteria above are met when all of them are done.

| Subphase | Scope | Depends on | Size |
|---|---|---|---|
| [13a](phase-13a-spikes-and-adrs.md) | Spikes S17 (COPY on CockroachDB), S18 (Excel, Parquet); ADRs for the transfer crate and the template engine | Phase 12 | M |
| [13b](phase-13b-pipeline-core.md) | `saveslot-transfer`: pipeline, error policy, compression, type mapping; today's export moved onto it | 13a | L |
| [13c](phase-13c-export-formats.md) | Export formats and dialog (IO-1, IO-3) | 13b | L |
| [13d](phase-13d-template-extractors.md) | Template extractors (IO-2) | 13a, 13c | M |
| [13e](phase-13e-import.md) | Import wizard and fast load paths (IO-4, IO-5) | 13b | L |
| [13f](phase-13f-cross-source-copy.md) | Cross-source copy, copy structure (IO-6, SC-12) | 13b, 13e | M |
| [13g](phase-13g-dump-restore.md) | Dump and restore through native tools (IO-7) | Phase 9 | L |
| [13h](phase-13h-run-sql-file.md) | Run SQL file (RUN-7) | Phase 9 | M |
| [13i](phase-13i-data-search.md) | Full-text data search (NAV-4) | Phase 12 | M |
| [13j](phase-13j-test-data.md) | Test data generator (GR-16) | 13e | M |

Suggested order: 13a → 13b, then 13c → 13d and 13e → 13f → 13j; 13g, 13h and 13i are independent and fit anywhere. The criteria that need large fixtures (10M rows, 2 GB files, 500 tables) are measured by benchmark or by hand and reported with the machine, not run in CI.

## Risks

- **Type mapping corner cases** (PG arrays → SQLite, CRDB `INT8` vs PG `int4` defaults): text fallback plus overrides; document the default table.
- **External tool zoo:** discovery heuristics are fallible; explicit path setting is always available.
- **Excel quirks** (dates as floats, merged cells): import preview makes problems visible before loading.

## Definition of done

Acceptance criteria green; extractor template API documented in `docs/user/extractors.md` and marked "stable from v0.10"; `docs/user/import-export.md` and `docs/user/dump-restore.md` written.
