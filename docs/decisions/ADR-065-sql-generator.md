# ADR-065: The SQL generator stages the script around the data

- **Status:** Accepted (Phase 14l).

## Context

The generator must write a schema, or a selection of it, with its rows, so that the file runs on an empty database and leaves nothing different.

## Decision

1. **The DDL is a diff from an empty schema**, so it has the same statements and order as every other change.
2. **With data the script has two halves.** Tables, types, sequences and functions come first. Foreign keys (servers), row security, views, materialized views, triggers, rules and policies come after the rows: they would constrain the load order, fire again, filter, or be filled from empty tables. Tables are loaded parents first. Sequence positions are set with `setval` at the end.
3. **Function bodies.** PostgreSQL scripts set `check_function_bodies = off` and reset it at the end. CockroachDB cannot, so there a function or procedure is created after the tables unless a table's own definition calls it (found by name in defaults, generated expressions and constraints). A function that calls another, or a view in its body, can still be out of order there.
4. **SQLite** keeps foreign keys in `CREATE TABLE`, so the script switches the checks off and back on. The pragma does nothing inside a transaction.
5. **Rows use their own writer**, `saveslot-transfer::sql_script`, not `FileSink`: statements and many tables share one file. It has the same shape (a writer thread behind a bounded channel) and nothing is committed after a failure or cancel.
6. **No common snapshot on servers.** Each `SessionHandle::stream` is a read-only transaction of its own, so tables are read at different moments. One snapshot for all would need driver support (exported snapshots, a fixed `AS OF SYSTEM TIME`); the user page says so.
7. **`COPY` output is for `psql`.** Our script runner does not send inline copy data.
8. **Capabilities stand in for two questions:** `LOCAL_FILE` for "a stream does not open its own transaction", `IDENTITY_COLUMNS` for "sequences feed columns". The schema crate, which is not UI, branches on the engine.
9. **The object choice is a checklist in the tool window**, not an explorer multi-select, which the tree does not have.

## Consequences

- "Drop first" uses `CASCADE` on servers and can remove dependants outside the selection.
- A selection is not closed over its dependencies.
