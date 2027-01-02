# Importing data

Load a CSV, TSV, JSON, Excel or Parquet file into an existing table or a new one. A wizard shows how the file is read and how each row will be loaded before anything is written, and the load runs in the background while you keep working.

## Where

- **Schema tree → right-click a table → Import data…** loads into that table (you can still switch to a new table in the wizard).
- **Schema tree → right-click a schema → Import into new table…** creates a table from the file.

Imports are refused on read-only connections. On a connection tagged **Production** the wizard asks you to confirm before it starts.

## The wizard

**1. File.** Pick the file. SaveSlot guesses the format from its name (`.csv`, `.tsv`, `.json`, `.jsonl`/`.ndjson`, `.xlsx`, `.parquet`; text files may also be `.gz` or `.zst` compressed) and, for text files, guesses:

- the **encoding** from a byte-order mark or the content (UTF-8, UTF-16, Windows-1252, Shift JIS, …); pick another if the preview shows wrong characters;
- the **delimiter** (comma, semicolon, tab or `|`) and the **quote** character;
- whether the **first row holds the column names**.

You can also skip a number of rows at the top (a title or notes before the header) and choose the text that means NULL (by default an empty field is an empty string). For Excel, pick the sheet. The first rows are shown as read.

**2. Table.** Either the table you opened the wizard on, or a new table: give its schema and name. Its columns are set up in the next step.

**3. Columns.**

- *Existing table:* each column of the table is matched to the file column with the same name, ignoring case, spaces and punctuation (`Order Date` matches `order_date`). Change the match with the buttons on its row, or choose **not loaded** so the column gets its default.
- *New table:* each file column becomes a column. Its name is cleaned up (`Order Date` becomes `order_date`) and its type is guessed from the first 100 rows: `integer`/`bigint`, `numeric`, `double precision`, `boolean`, `date`, `timestamp`, `timestamptz`, `uuid`, `jsonb` or `text` (SQLite: its own type names; DuckDB: `DECIMAL(38,10)` for `numeric` and `JSON` for `jsonb`). Values with a leading zero, such as `007` or postcodes, stay text. Change names and types freely, untick a column to leave it out, and edit the `CREATE TABLE` statement itself if you need constraints or defaults; once you edit it, it is used as written.

Each column can be transformed before loading:

| Transform | Effect |
|---|---|
| trim | Removes spaces at both ends. |
| empty → NULL | An empty value loads as NULL instead of an empty string. Needed for empty dates and numbers. |
| yes/no | `yes`, `y`, `on`, `t`, `1` load as true and `no`, `n`, `off`, `f`, `0` as false (any case). |
| date pattern | Reads dates written another way, such as `%d.%m.%Y` for `31.01.2026` or `%m/%d/%Y %H:%M` for `01/31/2026 14:05`. The patterns are [strftime](https://docs.rs/chrono/latest/chrono/format/strftime/) codes. |

The first 100 rows are shown as they will be loaded. A value that will not fit its column's type (a word in a number column, an impossible date) is shown in red with the reason, so you can add a transform or change the type before you start. The server has the final say: some problems, such as a duplicate key, only show up during the load.

**4. Options.**

- **Bad rows:**
  - *Stop and load nothing* (default): the first rejected row stops the import and everything is rolled back. The message names the file line.
  - *Skip them, stop after N:* rejected rows are skipped and listed in the summary; after N of them the import stops and is rolled back.
  - *Skip them and write them to a file:* rejected rows are written, as read, to a CSV file so you can fix and import them again; the reasons are in the summary.
  - DuckDB cannot skip a row: choose *Stop and load nothing*. The other two choices end the import with that reason.
- **Commit every N rows:** by default the whole file loads in one transaction, so a failure or a cancel leaves the table as it was. With a number, SaveSlot commits after every N rows: a failure or cancel then keeps what was committed.
- **Delete every row of the table first:** runs in the same transaction as the load, so if the import fails the old rows are still there. You must tick a second box to confirm.
- **Turn the table's triggers off during the load** (PostgreSQL only): faster, but triggers (audit logs, derived columns) do not run for the imported rows. It needs the table's owner and only works with one transaction.

Press **Import**. Progress is shown in the status bar and the task list, where the import can be cancelled. When it ends, a notification gives the rows loaded and rejected, the time and the rows per second, and the schema tree is refreshed.

## Formats

| Format | Notes |
|---|---|
| CSV, TSV | Quoted fields can span lines. A row with more or fewer fields than the header is rejected. A BOM is skipped. |
| JSON lines | One object per line. Columns are the keys of the first 1,000 objects, in the order they appear; a later object with a new key is rejected. Nested objects and arrays load as JSON text. Numbers keep every digit. |
| JSON array | One array of objects, read element by element, so large files use little memory. Same column rules as JSON lines. |
| Excel | `.xlsx` and `.xlsm`. Whole numbers load without `.0`; dates load as `2026-01-31` and date-times as `2026-01-31 14:05:00`. A cell with an Excel error (`#DIV/0!`) rejects its row. **Excel cannot tell an empty cell from an empty string**: both load as an empty string, unless you use *empty → NULL*. |
| Parquet | Typed columns load with their values written as the database expects them (timestamps in UTC, binary as bytes, decimals with their scale). A column type SaveSlot cannot read (lists, structs, maps) is named when you open the file. |

## How the rows are loaded

Each database uses its fastest way to load:

- **PostgreSQL:** `COPY … FROM STDIN`, hundreds of thousands of rows per second.
- **CockroachDB:** `INSERT` statements of up to 1,000 rows each (CockroachDB does not accept `COPY` from SaveSlot's driver), typically over 100,000 rows per second on one node.
- **SQLite:** one prepared `INSERT` reused for every row, inside a transaction.
- **DuckDB:** rows are appended to a temporary table and DuckDB converts them as it inserts them.
- **MySQL and MariaDB:** `LOAD DATA LOCAL INFILE` when the server has `local_infile` on, otherwise `INSERT` statements of many rows. The dialog says which one will be used.

Rows travel in batches of 5,000. If the server rejects a batch, SaveSlot loads that batch again row by row under a savepoint, so it can tell which rows are bad and load the others. Many bad rows make the load slower; the *stop after N* limit keeps it in check.

On MySQL and MariaDB a value the server would cut short or change counts as a bad row. Some things differ, because these servers commit a structure change at once:

- A table created by the import is dropped again if the import fails.
- **Replace** keeps the old table under another name until the load has worked, then drops it; it is refused for a table that other tables reference.
- A table stored without transactions (MyISAM) is loaded row by row. Rows loaded before a failure or a cancel stay, and it cannot be emptied first.

To turn on the faster load, set `local_infile=1` on the server. SaveSlot only ever sends the rows it is loading.

SQLite stores most values as given: a word in an `INTEGER` column is kept as text, not rejected. SaveSlot does convert for two kinds of column: in a `BOOLEAN` column `true`/`t` and `false`/`f` are stored as 1 and 0, and in a `BLOB` column a `\x…` hex value (as SaveSlot exports blobs) is stored as bytes.

### DuckDB

DuckDB has no savepoints, so a row it refuses ends the load, and everything since the last commit is undone. For a value that does not fit its column the message names the row and the column; for a duplicate key or another constraint it gives DuckDB's reason, which names the key.

A new number column is `DECIMAL(38,10)`, because DuckDB reads a bare `numeric` as three decimals. Its type is guessed from the first 100 rows, so a later value with more than ten decimals is refused rather than rounded: give the column another type, such as `DOUBLE` or `VARCHAR`. A table that was already there rounds as DuckDB always does.

## Round trips

A table exported to CSV, TSV, JSON lines, JSON, Excel or Parquet and imported again into a table of the same shape holds the same rows, on all three databases. The one exception is Excel, where NULL and empty text come back alike (see above).
