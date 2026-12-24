# Exporting data

Export a table, several tables, a query result, or the rows already on screen, to a file, a folder or the clipboard.

## Where

- **Table data tab → Export…** (Ctrl/Cmd+Shift+E) exports the table with the columns, filter and sort the grid currently shows, not just the loaded page.
- **Schema tree → right-click a table or view → Export…** exports all rows.
- **Schema tree → right-click a schema → Export tables…** exports several tables at once, one file per table in a folder. Untick the tables you don't want.
- **Query result → Export…** runs the statement again without the row limit, so a truncated result can be exported in full. Only one statement that returns rows can be exported.
- **Query result → Copy as CSV / Copy as JSON** (buttons in the footer under the result) copies just the rows already loaded in the grid; nothing is re-queried.

## Formats

| Format | Notes |
|---|---|
| CSV, TSV | Options below. TSV is CSV with tabs. |
| JSON (array), JSON lines | "Typed values" option below. JSON lines is one object per line. |
| XML | `<rows><row><col>…</col></row></rows>`; the root and row element names can be changed. NULL is an empty element with `null="true"`. Column names that are not valid XML names are adjusted (`order date` becomes `order_date`). |
| HTML table | A standalone page with one table; opens in any browser. |
| Markdown | A table you can paste into a README or an issue. |
| Excel | One `.xlsx` sheet with typed cells: numbers, true/false and dates are real Excel values. Numbers longer than Excel can hold exactly (more than 15 digits), dates before 1900 and time-zone timestamps stay text so nothing is rounded. Past 1,048,576 rows the export continues on a new sheet. |
| Parquet | Typed columns (numbers, booleans, dates, timestamps in UTC, binary). Exact decimals are kept as text. A value that cannot be stored in its column's type (for example `infinity` in a timestamp) stops the export and names the row and column. |
| SQL INSERT | Batches of rows per statement (100 by default), with or without the column list. |
| SQL UPDATE | One statement per row, matched on the table's primary key (or a unique key of NOT NULL columns). |
| SQL upsert | Insert or update, matched on the key: `INSERT … ON CONFLICT … DO UPDATE` for PostgreSQL, `UPSERT` for CockroachDB, `INSERT OR REPLACE` for SQLite. SQLite's form deletes the old row and inserts the new one, so columns you did not export get their defaults and delete triggers run; the dialog and the file say so. |

**Your own formats:** the Export dialog also lists your templates (extractors). Pick one to write the rows in any text format; see [Extractors](extractors.md).

SQL exports are written for the **dialect** you choose (PostgreSQL, CockroachDB, SQLite, MySQL or MariaDB; the source's by default), so you can export from one and run the file on another. The **table** name is filled in for you (without the default schema, so the SQL runs elsewhere too) and can be changed. For a query, name the table and, for UPDATE and upsert, the key columns. SaveSlot never runs the file; it is yours to review and run.

For MySQL and MariaDB, names are written in backticks and an upsert is `INSERT … ON DUPLICATE KEY UPDATE`. That form updates the row on **any** unique key that matches, not only the key shown, and the MySQL spelling needs MySQL 8.0.19 or newer.

## Destination

- **File:** one file. The extension follows the format and compression.
- **Folder:** one file per table, named after it (`public.orders.csv.gz`). Several tables always go to a folder.
- **Clipboard:** text formats, up to 8 MB; larger results need a file.
- **Compression:** gzip (`.gz`) or zstd (`.zst`) for text formats. Excel and Parquet are already compressed.
- **Open the folder when done** shows the file in your file manager when the export (or all the tables) finishes.

## Options

- **CSV:** delimiter (comma, semicolon, tab, pipe), header row, how NULL is written (empty, `NULL`, or your own text), quote every field, CRLF line endings, UTF-8 BOM (turn this on for Excel).
  With NULL written as empty, an empty string is written as `""` so the two can be told apart.
- **JSON / JSON lines:** all values are strings by default. "Typed values" writes numbers and booleans as JSON numbers/booleans and embeds `json`/`jsonb` columns as JSON; anything that doesn't fit stays a string.
- **CockroachDB:** "Consistent snapshot, slightly stale" reads from a follower replica so a long export doesn't fight busy writers.

## While it runs

An export uses its own connection, so browsing stays responsive. The status bar shows **N exports running**; click it for rows, size, speed and elapsed time, with **Cancel**, and **Show in folder** when done.
The file is written as `<name>.partial` and renamed when it finishes. Cancelling or a failure removes it and never touches an existing file with the same name. Two exports can run at once. Quitting with an export running asks first.

Exports are read-only (the connection is in a read-only transaction) and ignore the statement timeout from your settings. They do not include grid edits you have not applied.

## Background tasks

Exports run as background tasks. At most two run at once; more wait in the queue ("Waiting for a free slot") and start by themselves.
The status bar shows how many tasks are active and their combined progress; click it to open **Background tasks**, which lists queued, running and the last 50 finished tasks with rows, speed and time, and has **Cancel** and **Show in folder**.
Quitting while tasks are active lists them and asks: **Cancel all and quit** or **Keep running**.

## Services

Click the session count in the status bar to open **Services**: every open session with its state (Idle, Busy, In transaction, Transaction failed, Broken). **Cancel** interrupts a running statement, **Reconnect** appears when the connection is lost.
With a console active you can **Attach** it to another console's session: both then share one transaction (they show "Shared session"). **Detach** gives the console its own session again. Closing the console that owns a shared session hands the session to the next console.
