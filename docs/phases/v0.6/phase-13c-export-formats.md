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

- [x] Built-in extractors: CSV (RFC 4180; delimiter, quote, escape, header, NULL text, line ending, BOM), TSV, JSON array, JSON lines, XML (element names configurable), HTML table, Markdown, Excel (one sheet, typed cells), SQL `INSERT` (batch size, column list, target dialect), SQL `UPDATE` (by identity), SQL upsert (PG `INSERT … ON CONFLICT`, CRDB `UPSERT`, SQLite `INSERT OR REPLACE` with a warning about its semantics), Parquet.
- [x] Export dialog: source (table, query, result tab, several selected tables), format, per-format options, destination (file; folder with one file per table; clipboard for small results), compression, open folder when done.
- [x] Every text extractor available from Copy as (Excel and Parquet are binary: file only).

## Tests

- Snapshot test per writer over the type fixture table, per dialect where output differs.
- Round trip for formats with a reader once 13e lands (criterion 1).
- UI test: export three tables to a folder, compressed.

## Acceptance

Every IO-1 format exports the type fixture table on PG, CRDB and SQLite; a multi-table export writes one file per table.

## Implementation notes

- Writers live in `saveslot-transfer/src/format/` (`text.rs`: Markdown, XML, HTML; `sql.rs`; `excel.rs`; `parquet.rs`). Text and SQL rows are rendered by the Copy as functions in `saveslot-core::extract`, now public (`insert_statement`, `update_statement`, `upsert_statement`, `xml_row`, `html_row`, `md_row`, …).
- Excel past 1,048,576 rows: **new sheet** (decided here), header repeated. Type choices for Excel and Parquet are in ADR-049 §8.
- Several sources: the sidebar has single selection, so "several selected tables" is **Schema → Export tables…** with a checklist of the schema's tables. Each table is its own export task (two run at once).
- SQL table name defaults to the table without the source's default schema; `UPDATE`/upsert keys come from `describe_table` on the export session when the dialog leaves them empty.
- Type fixture: `Target::create_type_fixture` in `saveslot-conformance` (12 columns, four rows: ordinary, escaping, edge, all NULL). `tests/export_formats.rs` exports it in every format on every engine; the SQL INSERT output is loaded into a copy and compared with `EXCEPT` both ways, and the UPDATE and upsert output run against it. This found that SQLite blobs were written as `'\x…'` text; fixed in `sql_literal`.
- Snapshot tests per writer are unit tests next to each writer (fixed input rather than server output, so they do not depend on server versions). Per-dialect differences (literals, upsert form) are covered there.
- UI tests: three tables exported to a folder, gzip-compressed; a table exported as upsert to the clipboard with its composite key read from the server.
- Not done here: the round trip through readers (13e), and JSON lines/XML/HTML in the query result footer (it keeps Copy as CSV/JSON; the table grid has every format).
