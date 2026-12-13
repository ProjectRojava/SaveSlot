# ADR-060: How SaveSlot rebuilds a SQLite table

- **Status:** Accepted (Phase 14f).

## Context

SQLite's `ALTER TABLE` can add and drop some columns and rename things. Changing a type, a default, a constraint or a foreign key needs a new table. SQLite documents a 12-step procedure for this; two of its steps do not fit a list of statements run in one transaction.

## Decision

1. **In place** where SQLite allows it: adding a column with a constant default (or none) that is not a stored generated column, dropping a column that nothing uses, and creating or dropping an index. Everything else rebuilds the table.
2. **The rebuild** creates `saveslot_new_<table>`, copies the shared columns (and the `rowid`, unless a column of the new table is the rowid), keeps the `AUTOINCREMENT` counter, drops the old table and renames the new one. Indexes, triggers and every view that reads the table are dropped and created again. Each step is a statement of its own, labelled in the preview.
3. **Foreign keys** are switched off before `BEGIN` and on again after `COMMIT`: `PRAGMA foreign_keys` does nothing inside a transaction, and with enforcement on, dropping the old table would delete the rows that point at it. It is switched on afterwards even if the profile had it off; the setting lasts for the session.
4. **The check.** `PRAGMA foreign_key_check` reports violations as rows and never fails. A `SchemaStatement` can say it `must_return_nothing`; the SQLite runner runs it as a query and fails the change, before `COMMIT`, if it returns a row. Only the rebuilt tables and the tables that point at what changed are checked, so rows that were already broken elsewhere do not stop an unrelated change.
5. **Identifiers.** Constraint names SaveSlot or SQLite made up (`t_pkey`, `sqlite_autoindex_…`, `t_fk0`, `t_check1`) are not written, so SQLite makes them again.

## Consequences

- A row that already breaks a foreign key in a checked table stops the change. The message names the table.
- The server runner refuses a statement with `must_return_nothing`; no server generator writes one.
- The rebuild copies every row, so it takes as long as the table is large.
