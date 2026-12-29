# Guard rails

SaveSlot looks at every script before it sends it. What happens next depends on the statement and on the connection's colour tag (PROD, staging, dev, or none).

## What gets asked

On a **PROD** connection, SaveSlot asks first before:

- `UPDATE` or `DELETE` with no `WHERE`, or one that is always true (`WHERE true`, `WHERE 1 = 1`);
- `TRUNCATE` and `DROP`;
- schema changes (`CREATE`, `ALTER`, `COMMENT ON`, `GRANT`, …);
- anything SaveSlot does not understand (`CALL`, `DO`, `COPY … FROM`, `EXPLAIN ANALYZE`, …). Unknown statements are treated as writes.

A dialog lists the statements, shows the connection's name and colour, and offers **Run**, **Run in transaction and roll back**, and **Cancel**. The whole script is checked first, so nothing runs until you answer. `DELETE FROM t WHERE id = 1`, `INSERT`, `SELECT` and the like run without a question. Other connections run everything, as before.

A `SELECT` that calls a function is a read to SaveSlot, even if the function changes data. The guard rails do not look inside functions.

## Dry run

**Run in transaction and roll back** (Ctrl+Alt+Shift+Enter, Cmd+Alt+Shift+Enter on macOS) runs the statements inside a transaction and always rolls it back, so you see the row counts and any errors but the data stays as it was. Each result is marked **rolled back**. It is also available without a question on any connection.

A dry run is refused when the script contains `BEGIN`, `COMMIT` or `ROLLBACK`, or when the console already has a transaction open. Be aware that it cannot undo everything:

- sequences keep their advanced values;
- side effects outside the database (functions that call other systems) still happen;
- some statements cannot run in a transaction (`CREATE INDEX CONCURRENTLY`, `VACUUM`, `CREATE DATABASE`) and fail;
- CockroachDB restricts schema changes inside a transaction;
- locks are held until the dry run ends.

## Read-only connections

A read-only connection refuses writes, schema changes, unknown statements and anything that could switch off read-only mode (`BEGIN READ WRITE`, `SET default_transaction_read_only = off`, `PRAGMA x = …`, `ATTACH`). It says so before sending anything, and the script does not run at all. `SELECT`, `SHOW`, `SET search_path` and transaction control are fine.

## Changing the rules

Rules live in the `[guard]` table of `settings.toml`. Each key is `<tag>-<class>`, each value `allow`, `confirm` or `block`:

```toml
[guard]
prod-ddl = "block"            # no schema changes on PROD from the editor
prod-write-unbounded = "confirm"
staging-truncate = "confirm"  # ask on staging too
other-unknown = "confirm"
```

Tags are `prod`, `staging`, `dev` and `other` (untagged and custom-coloured connections). Classes are `session`, `write-bounded`, `write-unbounded`, `ddl`, `truncate`, `drop` and `unknown`. Reads and transaction control cannot be restricted. Keys SaveSlot does not recognise are ignored.

A blocked statement says which rule blocked it.
