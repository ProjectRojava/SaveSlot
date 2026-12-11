# Phase 13c: Export formats and dialog (IO-1, IO-3)

| | |
|---|---|
| **Parent** | [Phase 13](phase-13-data-movement.md) §13.3 |
| **Depends on** | 13b, 13a (S18) |
| **Unblocks** | 13d (Copy as lists every extractor) |
| **Size** | L |

## Goal

Export every common format, from a table, a query, a result tab or several tables at once, to a file, a folder or the clipboard, optionally compressed.

## Work

- [ ] Built-in extractors: CSV (RFC 4180; delimiter, quote, escape, header, NULL text, line ending, BOM), TSV, JSON array, JSON lines, XML (element names configurable), HTML table, Markdown, Excel (one sheet, typed cells), SQL `INSERT` (batch size, column list, target dialect), SQL `UPDATE` (by identity), SQL upsert (PG `INSERT … ON CONFLICT`, CRDB `UPSERT`, SQLite `INSERT OR REPLACE` with a warning about its semantics), Parquet.
- [ ] Export dialog: source (table, query, result tab, several selected tables), format, per-format options, destination (file; folder with one file per table; clipboard for small results), compression, open folder when done.
- [ ] Every extractor available from Copy as.

## Tests

- Snapshot test per writer over the type fixture table, per dialect where output differs.
- Round trip for formats with a reader once 13e lands (criterion 1).
- UI test: export three tables to a folder, compressed.

## Acceptance

Every IO-1 format exports the type fixture table on PG, CRDB and SQLite; a multi-table export writes one file per table.
