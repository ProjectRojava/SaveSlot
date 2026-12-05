# Transactions

Each console (query tab) has a **transaction mode**, shown in the toolbar as `Tx: …`. Click it to change.

| Mode | What SaveSlot does |
|---|---|
| **Auto-commit** | Nothing. Every statement commits by itself, as the database normally does. |
| **Manual** | Starts a transaction before your first statement. Nothing is saved until you press **Commit**. |
| **Smart** | Reads (`SELECT`, `SHOW`, `EXPLAIN`…) run directly. The first statement that writes or changes the schema starts a transaction, and the console stays in it until you commit or roll back. |

**Smart is the default for connections tagged PROD**, so an `UPDATE` there never commits by itself. Other connections start in Auto-commit.

SaveSlot decides from the statement text, and errs on the side of "this writes": a `SELECT` that calls a function which changes data is treated as a read, so use Manual mode if you rely on such functions. `SET`, `VACUUM`, `CREATE DATABASE` and `… CONCURRENTLY` are never wrapped in a transaction because the server refuses to run them in one. If you type your own `BEGIN`, `COMMIT` or `ROLLBACK`, SaveSlot leaves the transaction to you.

## While a transaction is open

- The badge shows how long it has been open and how many statements it holds: `Tx open 12s · 3 statements`. If a statement fails the badge says the transaction must be rolled back.
- **Commit** (Ctrl+Alt+Enter) and **Rollback** end it. Closing the tab, disconnecting or quitting asks what to do with it.
- **Savepoint** marks a point you can return to; one `↩ sp_1` button per savepoint rolls back to it (later savepoints are dropped, the one you rolled back to stays). Savepoints you type yourself appear too.
- After 5 minutes idle (Settings → Connections) SaveSlot warns once that the transaction is still holding locks.

## Isolation level

The second toolbar button picks the level used the next time SaveSlot starts a transaction: the server default, `READ COMMITTED`, `REPEATABLE READ` (PostgreSQL only) or `SERIALIZABLE`. It cannot be changed while a transaction is open. CockroachDB offers `READ COMMITTED` only if the cluster has enabled it.
