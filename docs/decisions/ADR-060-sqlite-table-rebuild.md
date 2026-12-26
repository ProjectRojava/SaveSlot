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
6. **Only the ticked changes.** A comparison lets the user leave changes out (ADR-068), while a rebuild writes a whole table. So the generators, on every engine, never see the target model: `script` first makes the left model with the given changes applied and nothing else (`applied.rs`), and they read what is new from that. The rebuilt table, the copied columns, the `rowid` rule, the counter, and the indexes, triggers and views that are created again all follow from it: what is not ticked comes back with its old definition. What a change cannot be made without is one of its dependencies (`diff/needs.rs`), so it is ticked too: the column a constraint, index, trigger or view reads, what reads a column that is dropped, the type or sequence a column uses and the function a trigger calls, and in SQLite the changes of key, options and types that together decide which columns hold NULL. The two halves of a replacement, such as an old and a new key, are ticked together (ADR-068). A few other changes need each other, such as some of a key and the options of its table. A dependency cannot say that, so the script is refused with an error that names the table and what to tick. A property test runs random ticks on real files and compares again: exactly the changes that were not ticked are left, and no value is lost.

## Consequences

- A row that already breaks a foreign key in a checked table stops the change. The message names the table.
- The server runner refuses a statement with `must_return_nothing`; no server generator writes one.
- The rebuild copies every row, so it takes as long as the table is large.
