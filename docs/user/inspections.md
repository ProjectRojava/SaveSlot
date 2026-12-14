<!-- Generated from the inspection registry by `saveslot-lang`; do not edit. Run `UPDATE_DOCS=1 cargo test -p saveslot-lang inspections_page` to regenerate. -->

# Inspections

Inspections find mistakes that the server would accept (or that it would reject late) while you type: a `DELETE` with no `WHERE`, a comparison with `NULL`, a `NOT IN` over a column that can be empty. They show as underlines in the editor and in the **Problems** tab, and many have a fix on `Alt+Enter`.

An inspection says nothing next to a syntax error, and nothing about a name or type SaveSlot has not loaded yet.

## Changing how loud an inspection is

Inspections are set in `inspections.toml` in the configuration folder (**Settings → Open config folder**):

```toml
[inspections]
null-comparison = "error"
unused-alias = "off"
```

Each value is `error`, `warning`, `weak-warning` or `off`. An unknown name or value is reported in the console's **Output** and ignored; the rest of the file still applies.

## Turning one off for a statement or a file

Put a comment directly in front of the statement:

```sql
-- saveslot:ignore delete-without-where
DELETE FROM scratch;
```

Several names are separated by commas. `-- saveslot:ignore-file <name>` hides an inspection in the whole script. A suppression that hides nothing is itself reported as a weak warning (`unused-suppression`), so stale ones do not pile up.

## The inspections

| Name | Default | Engines |
|---|---|---|
| [`delete-without-where`](#delete-without-where) | warning | all engines |
| [`null-comparison`](#null-comparison) | warning | all engines |
| [`type-mismatch`](#type-mismatch) | warning | PostgreSQL, CockroachDB |
| [`not-in-nullable`](#not-in-nullable) | warning | all engines |
| [`unused-cte`](#unused-cte) | warning | all engines |
| [`unused-alias`](#unused-alias) | weak warning | all engines |
| [`order-by-in-subquery`](#order-by-in-subquery) | weak warning | all engines |
| [`implicit-cross-join`](#implicit-cross-join) | warning | all engines |
| [`group-by-missing`](#group-by-missing) | error | PostgreSQL, CockroachDB |
| [`non-sargable`](#non-sargable) | weak warning | all engines |
| [`select-star-in-view`](#select-star-in-view) | warning | all engines |
| [`unsupported-syntax`](#unsupported-syntax) | warning | PostgreSQL, SQLite |
| [`search-path-shadowing`](#search-path-shadowing) | off | PostgreSQL, CockroachDB |

### UPDATE or DELETE that affects every row

**`delete-without-where`**. Default: warning.

An UPDATE or DELETE with no WHERE clause, or with one that is always true (`WHERE 1 = 1`), changes every row of the table. On a connection tagged production this is an error; the guard rails block it as well.

```sql
DELETE FROM users
```

### Comparison with NULL using = or <>

**`null-comparison`**. Default: warning.

`x = NULL` and `x <> NULL` are never true, so the condition matches no rows. Use `IS NULL` or `IS NOT NULL`.

```sql
SELECT * FROM users WHERE email = NULL
```

### Comparison between types the server cannot compare

**`type-mismatch`**. Default: warning.

PostgreSQL and CockroachDB have no `=` between, for example, text and a number or uuid and text. The statement fails with `operator does not exist`. Cast one side. Quoted literals are not reported: they take the type of the other side.

```sql
SELECT * FROM users WHERE email = 1
```

### NOT IN over a column that can be NULL

**`not-in-nullable`**. Default: warning.

`x NOT IN (subquery)` is never true for any row when the subquery returns a NULL, which is a common cause of queries that silently return nothing. Use NOT EXISTS, or exclude the NULLs.

```sql
SELECT * FROM users WHERE id NOT IN (SELECT user_id FROM orders)
```

### Unused WITH query

**`unused-cte`**. Default: warning.

A WITH query that nothing reads is dead code. A WITH query that changes data (INSERT, UPDATE, DELETE) is not reported: it runs even when unused.

```sql
WITH w AS (SELECT id FROM users) SELECT 1
```

### Unused table alias

**`unused-alias`**. Default: weak warning.

A table alias that no column is qualified with only adds noise. Aliases that SQL requires (on a derived table or a function in FROM) are not reported.

```sql
SELECT id FROM users u
```

### ORDER BY in a subquery without LIMIT

**`order-by-in-subquery`**. Default: weak warning.

The order of a subquery or WITH query is not kept unless the query has LIMIT, OFFSET or FETCH, so the ORDER BY costs a sort for nothing. `DISTINCT ON` and `ARRAY(…)` need it and are not reported.

```sql
SELECT * FROM (SELECT id FROM users ORDER BY id) t
```

### Tables joined without a condition

**`implicit-cross-join`**. Default: warning.

Tables listed with commas in FROM and not tied together by a condition in WHERE produce every combination of their rows.

```sql
SELECT * FROM users, orders
```

### Column missing from GROUP BY

**`group-by-missing`**. Default: error.

A column in the select list that is neither grouped nor inside an aggregate makes the server reject the query. A table's columns count as grouped when its whole primary key is.

```sql
SELECT user_id, status, count(*) FROM orders GROUP BY user_id
```

### Function on an indexed column in a condition

**`non-sargable`**. Default: weak warning.

Applying a function or a cast to a column that starts an index stops the server from using that index for the condition. Compare the bare column, or create an index on the expression.

```sql
SELECT * FROM users WHERE lower(email) = 'a'
```

### SELECT * in a view or INSERT … SELECT

**`select-star-in-view`**. Default: warning.

A view defined with `SELECT *` keeps the columns the table had when it was created, and `INSERT … SELECT *` breaks silently when a column is added or reordered. List the columns.

```sql
CREATE VIEW v AS SELECT * FROM users
```

### Syntax the connected server version does not have

**`unsupported-syntax`**. Default: warning.

The statement uses a feature that was added in a later version than the one the connection reports (for example MERGE before PostgreSQL 15, or RETURNING before SQLite 3.35). Nothing is reported while the server version is unknown.

```sql
MERGE INTO users u USING orders o ON u.id = o.user_id WHEN MATCHED THEN DELETE
```

### Name found in a later schema of the search path

**`search-path-shadowing`**. Off by default; weak warning when turned on.

An unqualified table that is found in the second or a later schema of the search path would silently change meaning if a table of the same name were created in an earlier schema. Off by default: it is noisy in databases that use several schemas on purpose.

```sql
SET search_path TO public, audit; SELECT * FROM log
```

### `unused-suppression`

A `saveslot:ignore` comment that hides nothing, or that names something that is not an inspection. Weak warning; it cannot be turned off, because it only ever reports your own comments.
