# Query parameters

Write `:id` in a script and SaveSlot asks for its value when you run it, then sends the value to the server separately from the SQL. A value can never change what the statement does, so `1; DROP TABLE users` is just a (probably unmatched) value.

```sql
SELECT * FROM orders WHERE user_id = :user_id AND placed_at >= :since;
```

## Notations

| Written | Meaning | Where it is on |
|---|---|---|
| `:name` | named parameter | everywhere |
| `?`, `?1` | positional parameter | SQLite by default |
| `$1`, `$2` | numbered parameter | everywhere |
| `${name}` | **text substitution** (see below) | everywhere |

Using one name twice asks once. Text inside strings, comments, quoted names and `$$…$$` bodies is never a parameter, and `::` casts and array slices such as `a[lo:hi]` are left alone.

### The `?` question

On PostgreSQL and CockroachDB `?` is also a JSON operator (`data ? 'key'`), so it is **off** by default there. If you switch it on, a `?` right after a value (`data ? 'key'`) still counts as the operator, and a `?` after `=`, `(`, `,` or a word like `LIMIT` is a parameter.

Change what a dialect recognises in `settings.toml`:

```toml
[parameters]
postgres-question-mark = true
sqlite-dollar-brace = false
```

Keys are `<dialect>-<notation>` with dialect `postgres`, `cockroachdb` or `sqlite` and notation `colon-named`, `question-mark` or `dollar-brace`.

## The dialog

Running a script that has parameters opens a dialog with one row per parameter: its notation, its type, the value and a **NULL** box. The type is guessed from what the parameter is compared with (`id = :id` takes the type of `id`); when SaveSlot cannot tell it says `text` and the server converts the value if it can. Enter runs.

The values you used before appear as buttons ("Before: 42"), and the last one is filled in. They are remembered per console, the last ten per name, and are forgotten when you close the console. Names that say password, secret, token, key or PIN, such as `:db_password`, `:key` or `:access_key`, are masked and never remembered. An ordinary `:customer_key` is remembered.

History records the statement as you wrote it, with `:id`, not the value.

## `${name}`: text substitution

`${table}` is pasted into the statement as text, for the cases a value cannot cover (a table or column name). The dialog then shows the final statement, and the guard rails judge that final statement. A pasted value is SQL, not data: only use it with values you trust. It cannot be NULL.

## Limits

- With parameters, a statement whose result has two columns of the same name is refused; add `AS` names.
- `SHOW`, `EXPLAIN` and similar statements that return non-text columns do not run with parameters.
- Error positions are not shown for statements with parameters.
- SQLite binds text and relies on the column's type affinity.
