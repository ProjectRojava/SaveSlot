# Search data

Find a value, such as an email address, an order number or a name, in every table of a database and open the rows that contain it.

## Where

- **Schema tree → right-click a database → Search data…** searches every schema.
- **Schema tree → right-click a schema → Search data…** starts with that schema chosen.

The search window keeps its results while it stays open on the same database. You can open a row, look at it, and choose **Search data…** again to come back to the list.

## Options

- **Find:** the text to look for. Press Enter to search.
- **Mode:**
  - **Contains:** the text appears anywhere in the value. `%` and `_` are matched as themselves, not as wildcards.
  - **Exact:** the whole value equals the text.
  - **Regular expression:** PostgreSQL and CockroachDB only.
- **Match case:** off by default. On SQLite, case is ignored for the letters A–Z only.
- **Also search:** text columns are always searched. Tick **Numbers**, **UUIDs** or **JSON** to also search those columns as text. Other types (dates, binary, arrays, geometry) are not searched.
- **Schemas:** which schemas to search. System schemas are not offered.
- **Tables:** a comma-separated list of table names, with `*` for any characters (`order*, *_log`). Leave it empty to search every table. Case is ignored.
- **Rows per table:** how many matching rows to show for each table (1–1000, default 20). A table with more says "more not shown".

Tables, partitioned tables and materialized views are searched. Views are not searched, because running one can be costly and it shows rows that are already in its tables. The partitions of a partitioned table are searched through their parent.

## Results

Results come in table by table while the search runs. Each table shows its matching rows: the row's key, then the columns where the text appears, cut around the match. A table that could not be searched shows its error in red.

Click a row to open its table filtered to that row (by its key, or by the searched columns when the table has no key).

## Speed and cancelling

The search uses several connections at once, up to **Settings → Connections → Sessions per connection**, and searches one table on each. It reads only the matching rows, but the database still has to look through every row of each table. This is slow on very large tables without an index that fits. The connection's statement timeout applies to each table: a table that takes longer shows a timeout error, and the search goes on with the next table.

**Cancel search** stops the search right away: the running queries are cancelled and no further tables are searched. The results found so far stay.

## What the search sends

The text is always sent as a query parameter, never written into the SQL. On PostgreSQL and CockroachDB, each table is searched with `column::text ILIKE $1` (or `LIKE`, `=`, `~*` and `~`, depending on the options). On SQLite it is `CAST(column AS TEXT) LIKE $1 ESCAPE '\'` (or `instr`, `=`, `COLLATE NOCASE`). Each query reads at most one row more than the **Rows per table** setting.
