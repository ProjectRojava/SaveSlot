<!-- Generated from the inspection registry by `saveslot-lang`; do not edit. Run `UPDATE_DOCS=1 cargo test -p saveslot-lang the_shipped_page` to regenerate. -->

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
| [`json-syntax`](#json-syntax) | error | all engines |
| [`jsonpath-syntax`](#jsonpath-syntax) | error | PostgreSQL |
| [`plpgsql-syntax`](#plpgsql-syntax) | error | all engines |
| [`plpgsql-unresolved`](#plpgsql-unresolved) | error | all engines |
| [`plpgsql-ambiguous-name`](#plpgsql-ambiguous-name) | error | all engines |
| [`plpgsql-unused-variable`](#plpgsql-unused-variable) | weak warning | all engines |
| [`plpgsql-cockroachdb-unsupported`](#plpgsql-cockroachdb-unsupported) | warning | CockroachDB |
| [`implicit-commit-in-transaction`](#implicit-commit-in-transaction) | warning | MySQL, MariaDB |
| [`non-aggregated-column`](#non-aggregated-column) | warning | MySQL, MariaDB |
| [`unsupported-syntax-for-version`](#unsupported-syntax-for-version) | warning | MySQL, MariaDB |

<a id="delete-without-where"></a>

### UPDATE or DELETE that affects every row

**`delete-without-where`**. Default: warning.

An UPDATE or DELETE with no WHERE clause, or with one that is always true (`WHERE 1 = 1`), changes every row of the table. On a connection tagged production this is an error; the guard rails block it as well.

```sql
DELETE FROM users
```

<a id="null-comparison"></a>

### Comparison with NULL using = or <>

**`null-comparison`**. Default: warning.

`x = NULL` and `x <> NULL` are never true, so the condition matches no rows. Use `IS NULL` or `IS NOT NULL`.

```sql
SELECT * FROM users WHERE email = NULL
```

<a id="type-mismatch"></a>

### Comparison between types the server cannot compare

**`type-mismatch`**. Default: warning.

PostgreSQL and CockroachDB have no `=` between, for example, text and a number or uuid and text. The statement fails with `operator does not exist`. Cast one side. Quoted literals are not reported: they take the type of the other side.

```sql
SELECT * FROM users WHERE email = 1
```

<a id="not-in-nullable"></a>

### NOT IN over a column that can be NULL

**`not-in-nullable`**. Default: warning.

`x NOT IN (subquery)` is never true for any row when the subquery returns a NULL, which is a common cause of queries that silently return nothing. Use NOT EXISTS, or exclude the NULLs.

```sql
SELECT * FROM users WHERE id NOT IN (SELECT user_id FROM orders)
```

<a id="unused-cte"></a>

### Unused WITH query

**`unused-cte`**. Default: warning.

A WITH query that nothing reads is dead code. A WITH query that changes data (INSERT, UPDATE, DELETE) is not reported: it runs even when unused.

```sql
WITH w AS (SELECT id FROM users) SELECT 1
```

<a id="unused-alias"></a>

### Unused table alias

**`unused-alias`**. Default: weak warning.

A table alias that no column is qualified with only adds noise. Aliases that SQL requires (on a derived table or a function in FROM) are not reported.

```sql
SELECT id FROM users u
```

<a id="order-by-in-subquery"></a>

### ORDER BY in a subquery without LIMIT

**`order-by-in-subquery`**. Default: weak warning.

The order of a subquery or WITH query is not kept unless the query has LIMIT, OFFSET or FETCH, so the ORDER BY costs a sort for nothing. `DISTINCT ON` and `ARRAY(…)` need it and are not reported.

```sql
SELECT * FROM (SELECT id FROM users ORDER BY id) t
```

<a id="implicit-cross-join"></a>

### Tables joined without a condition

**`implicit-cross-join`**. Default: warning.

Tables listed with commas in FROM and not tied together by a condition in WHERE produce every combination of their rows.

```sql
SELECT * FROM users, orders
```

<a id="group-by-missing"></a>

### Column missing from GROUP BY

**`group-by-missing`**. Default: error.

A column in the select list that is neither grouped nor inside an aggregate makes the server reject the query. A table's columns count as grouped when its whole primary key is.

```sql
SELECT user_id, status, count(*) FROM orders GROUP BY user_id
```

<a id="non-sargable"></a>

### Function on an indexed column in a condition

**`non-sargable`**. Default: weak warning.

Applying a function or a cast to a column that starts an index stops the server from using that index for the condition. Compare the bare column, or create an index on the expression.

```sql
SELECT * FROM users WHERE lower(email) = 'a'
```

<a id="select-star-in-view"></a>

### SELECT * in a view or INSERT … SELECT

**`select-star-in-view`**. Default: warning.

A view defined with `SELECT *` keeps the columns the table had when it was created, and `INSERT … SELECT *` breaks silently when a column is added or reordered. List the columns.

```sql
CREATE VIEW v AS SELECT * FROM users
```

<a id="unsupported-syntax"></a>

### Syntax the connected server version does not have

**`unsupported-syntax`**. Default: warning.

The statement uses a feature that was added in a later version than the one the connection reports (for example MERGE before PostgreSQL 15, or RETURNING before SQLite 3.35). Nothing is reported while the server version is unknown.

```sql
MERGE INTO users u USING orders o ON u.id = o.user_id WHEN MATCHED THEN DELETE
```

<a id="search-path-shadowing"></a>

### Name found in a later schema of the search path

**`search-path-shadowing`**. Off by default; weak warning when turned on.

An unqualified table that is found in the second or a later schema of the search path would silently change meaning if a table of the same name were created in an earlier schema. Off by default: it is noisy in databases that use several schemas on purpose.

```sql
SET search_path TO public, audit; SELECT * FROM log
```

<a id="json-syntax"></a>

### Malformed JSON in a string

**`json-syntax`**. Default: error.

A string that is cast to json or jsonb, stored in a json column or passed to a JSON function is not valid JSON, so the server will reject it. The underline is where the text stops being JSON.

```sql
SELECT '{"a": }'::jsonb
```

<a id="jsonpath-syntax"></a>

### Malformed JSONPath in a string

**`jsonpath-syntax`**. Default: error.

A string used as a jsonpath (a cast to jsonpath, the right side of @? or @@, or the path argument of jsonb_path_* functions) is not valid, so the server will reject it. PostgreSQL only.

```sql
SELECT jsonb_path_query(payload, '$.a[') FROM events
```

<a id="plpgsql-syntax"></a>

### PL/pgSQL block structure

**`plpgsql-syntax`**. Default: error.

The body of a PL/pgSQL function, procedure or DO block is missing a BEGIN, END, THEN, LOOP or semicolon, so the server will not create it. Embedded SQL is not checked for syntax here.

```sql
DO $$ BEGIN IF true THEN NULL; END $$
```

<a id="plpgsql-unresolved"></a>

### Name that is neither a variable nor a column

**`plpgsql-unresolved`**. Default: error.

A name in a PL/pgSQL body is not a parameter, a declared or loop variable, a trigger's NEW or OLD, or a column of the query it is in. The server reports it when the function first runs, not when it is created.

```sql
DO $$ BEGIN x := 1; PERFORM y; END $$
```

<a id="plpgsql-ambiguous-name"></a>

### Name that is both a variable and a column

**`plpgsql-ambiguous-name`**. Default: error.

A name in a query inside a PL/pgSQL body is a variable and also a column of a table in that query. PostgreSQL's default (`plpgsql.variable_conflict = error`) stops with "column reference is ambiguous". Qualify the column with its table or the variable with the block label, or rename the variable.

```sql
DO $$ DECLARE email text := 'a'; BEGIN PERFORM 1 FROM users WHERE email = email; END $$
```

<a id="plpgsql-unused-variable"></a>

### Variable or parameter that is never used

**`plpgsql-unused-variable`**. Default: weak warning.

A variable or parameter of a PL/pgSQL function is declared and never read or assigned. Names that start with an underscore are left alone.

```sql
DO $$ DECLARE x int; BEGIN NULL; END $$
```

<a id="plpgsql-cockroachdb-unsupported"></a>

### PL/pgSQL construct CockroachDB does not run

**`plpgsql-cockroachdb-unsupported`**. Default: warning.

CockroachDB runs a subset of PL/pgSQL. Measured on v26.4: PERFORM, EXECUTE, FOREACH, GET DIAGNOSTICS, CASE statements, loops over a query, FOUND and %TYPE are not implemented. Reported only on CockroachDB connections.

```sql
DO $$ BEGIN PERFORM 1; END $$
```

<a id="implicit-commit-in-transaction"></a>

### Statement that commits the open transaction

**`implicit-commit-in-transaction`**. Default: warning.

On MySQL and MariaDB, DDL, `LOCK TABLES`, account statements and a second `BEGIN` commit the open transaction by themselves, so the changes before them can no longer be rolled back. Only reported after a `BEGIN`, `START TRANSACTION` or `SET autocommit = 0` earlier in the script.

```sql
BEGIN; UPDATE users SET name = 'x' WHERE id = 1; CREATE TABLE t (a int)
```

<a id="non-aggregated-column"></a>

### Column that is neither grouped nor aggregated

**`non-aggregated-column`**. Default: warning.

With `ONLY_FULL_GROUP_BY` off, MySQL and MariaDB accept a select list column that is not in the `GROUP BY` and not inside an aggregate, and return the value of any one row of the group. Reported only when the session's `sql_mode` is known to lack `ONLY_FULL_GROUP_BY`, and not for queries with a join (the server may deduce the column from a key).

```sql
SELECT user_id, status, count(*) FROM orders GROUP BY user_id
```

<a id="unsupported-syntax-for-version"></a>

### MySQL or MariaDB syntax newer than the connected server

**`unsupported-syntax-for-version`**. Default: warning.

The statement uses a feature the connected server's version does not have or does not enforce yet: `LATERAL` before MySQL 8.0.14, window functions and `WITH` before MySQL 8.0 and MariaDB 10.2, `CHECK` constraints before MySQL 8.0.16 and MariaDB 10.2.1 (they are accepted and ignored), `INVISIBLE` columns before MySQL 8.0.23 and MariaDB 10.3.3. Nothing is reported while the server version is unknown. `RETURNING` on MySQL is a syntax error.

```sql
SELECT * FROM users u, LATERAL (SELECT 1 AS x FROM orders o WHERE o.user_id = u.id) d
```

### `unused-suppression`

A `saveslot:ignore` comment that hides nothing, or that names something that is not an inspection. Weak warning; it cannot be turned off, because it only ever reports your own comments.
