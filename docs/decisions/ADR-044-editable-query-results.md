# ADR-044: Query results are editable when the statement's shape and the server's column origins both name one table, and its key is in the result

- **Status:** Accepted (Phase 12j). Builds on ADR-009 (row identity), ADR-003 (text protocol), ADR-022/025 (`saveslot-sql`, `saveslot-lang`).

## Context

Phase 12j lets users edit the rows of a query result in a console, not only a table's Data tab. Questions:

1. How to know that a result row is exactly one table row, and which table column each result column is.
2. How to get column origins from each engine.
3. Which transaction and session the edits are applied on, given that a console may have its own transaction open.
4. What the result shows after an apply, and what happens to unapplied edits when the user runs again.

## Decision

- **Two independent sources must agree** (`saveslot_core::result_edit`):
  - The **statement's shape** (`saveslot_lang::query_shape`): the outer statement is a read-only `SELECT` with exactly one table in `FROM`, no join, `GROUP BY`/`HAVING`/`DISTINCT`, set operation, `WITH`, subquery/function/`VALUES` source. Subqueries in `WHERE` or the select list do not change what a row is and are allowed.
  - The **column origins** from the server: every column that has an origin names the same table. Columns without an origin are expressions and read-only; a second copy of a column is read-only too.
  Shape alone misses views and functions that look like tables; origins alone accept `SELECT DISTINCT` or `GROUP BY` of plain columns (the server still reports origins for them). Together they are conservative: anything either one doubts is refused with a reason.
- **Identity** is the table's `TableDescription` (ADR-009), read on the console's session after the run: the row identity must exist and every identity column must be in the result. The reasons are typed (`NotEditable`) and translated at the UI edge.
- **Origins per engine** (`ColumnMeta::origin: Option<ColumnOrigin>`): PostgreSQL and CockroachDB report table oid and column number in the row description of the prepared statement (`tokio_postgres::Column::table_oid/column_id`); the session resolves the oid with one catalog query filtered by oid (`QueryId::OriginTable`; fast on CockroachDB too). SQLite names schema, table and column via `sqlite3_column_{database,table,origin}_name` (rusqlite's `column_metadata` feature). Results from paths without a prepared statement have no origins and are simply not editable.
- **Apply** uses the same `plan` and `SessionHandle::apply` as a table tab, on the **console's own session**, which avoids a second connection blocking on the console's locks. Because apply issues its own `BEGIN … COMMIT`, it is **refused while the console has a transaction open** (its `COMMIT` would also commit the user's work), and while a run or another apply is in progress.
- **After apply** the result's statement runs again (bounded by the console's row limit) and replaces the rows in place, and editability is checked again. Applied statements go to history like a table tab's.
- **Unapplied edits are kept:** a result with pending changes survives the next run like a pinned one; closing the console, disconnecting and quitting ask first. Edits are keyed by row identity, so local sorting and filtering of the result are safe. A result's grid now finds its tab by entity, not by the index it had when created, since kept results move.
- **Scope:** existing rows only (edit, set NULL, revert, delete). New rows belong in the table's Data tab. Enum columns use the text editor in results (labels are not fetched).

## Consequences

- `SELECT id, email FROM users WHERE …` is editable; joins, aggregates, `DISTINCT` and results without the key say why.
- Each finished run costs one or two catalog reads per row result that passes the local checks, on the console's session after the run.
- A parameterised query cannot be re-run after apply (the binds are not kept with the result); the Output panel says the apply succeeded and the re-run failed.
- Views are refused for now (their description has no row identity), even simple updatable ones.
