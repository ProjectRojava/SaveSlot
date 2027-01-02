# Copying tables between connections

Copy a table, every table of a schema, or a query result into another schema, database or saved connection, including from one kind of database to another (PostgreSQL, CockroachDB, SQLite, MySQL, MariaDB, DuckDB). SaveSlot creates the target table with matching types, or adds to or replaces one that exists. Rows stream from the source into the target, so even very large tables use little memory. You can also copy only the structure.

## Where

- **Schema tree → right-click a table → Copy to…**
- **Schema tree → right-click a schema → Copy tables to…** copies each table of the schema.
- **Drag a table onto a schema** in the tree. The dialog opens with that schema as the target.
- **Query results → the copy icon (Copy to a table…)** copies the result of a query. Only a single `SELECT` (or another statement that returns rows) can be copied.

## The dialog

- **To connection:** this connection, or any saved connection. If a saved connection's password is not in the keychain, the dialog asks for it. A read-only connection is refused before anything runs.
- **Database, schema and table:** where the rows go. A single table keeps its name, or gets `_copy` added when it is copied into the same schema. Several tables keep their names.
- **Mode:**
  - **Create** makes a new table and fails if it exists.
  - **Append** adds rows to an existing table. Its columns must match by name.
  - **Replace** drops the target table and creates it again. You must confirm this, because it deletes the target's rows.
- **Columns:** each source column with its type and the type it will have in the target. **≈** marks a type the target can only approximate. For example, `interval` becomes `text` in SQLite, and very large numbers lose precision in SQLite's `REAL`. For a single table you can type your own target type per column.
- **Indexes** and **foreign keys** are copied with the table unless you untick them. The preview shows what is created, and what cannot be copied is listed under **Not copied**:
  - **Indexes** are built after the rows are loaded, which is faster. Partial indexes, expression indexes and indexes other than b-tree are not copied.
  - **Foreign keys** are added last and point to tables of the same name in the target schema. If one cannot be added, for example because the referenced table was not copied, the copy still finishes and the summary says why.
- **Structure only** creates the tables, keys and indexes without rows. It cannot be combined with **Append**.
- **Bad rows:** stop at the first row the target refuses (nothing is loaded), or skip bad rows and stop after a number of them.

The statements are shown before anything runs. On a connection tagged **Production** you must confirm before the copy starts.

## How it runs

The copy runs in the background, with progress in the status bar and in **Background tasks**, and can be cancelled. It uses two connections, one reading and one writing, so the source is read while the target loads. The target is loaded the way an import is: `COPY` on PostgreSQL, multi-row `INSERT` on CockroachDB, a prepared `INSERT` on SQLite, a temporary table on DuckDB, and `LOAD DATA` or multi-row `INSERT` on MySQL and MariaDB. Everything is one transaction, so a failed or cancelled copy leaves the target as it was.

As a guide, on a laptop 10 million rows copied from PostgreSQL into SQLite in about 5 seconds, and from SQLite into CockroachDB in about 40 seconds. Memory use grew by less than 15 MB either way.

## Things to know

- On MySQL and MariaDB a database is a schema. These servers commit a structure change at once, so **Replace** keeps the old table under another name until the rows are in, and an abandoned copy into a table without transactions (MyISAM) keeps the rows already loaded.
- A time with a time zone copied into MySQL or MariaDB is stored in UTC; a `TIMESTAMP` copied out of them is marked as UTC.
- A long text or binary primary or unique key becomes `varchar(768)` or `varbinary(3072)` on MySQL and MariaDB, the longest they can index, and a long index covers the first 191 characters.
- Copying a **query result** (not a table) whose columns are times with a zone from PostgreSQL into MariaDB fails those rows. Copy the table, or convert in the query with `AT TIME ZONE 'UTC'`.
- Into DuckDB, a `numeric` with no precision becomes `DECIMAL(38,10)`. A value with more than ten decimals or 28 digits before the point is refused: type another target type for the column. DuckDB cannot skip bad rows.
- SQLite stores large integers and decimals as 64-bit numbers, so `numeric` values beyond about 15 significant digits are rounded when copied into or out of SQLite.
- Only one connection is open per window, so you cannot drag a table onto another connection. Choose the connection in the dialog instead.
