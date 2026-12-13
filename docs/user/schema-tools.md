# Schema tools

## Dropping an object

Right-click a table, view or other object in the explorer and choose **Drop…**.

SaveSlot first reads the current state of the database, then shows:

- **What depends on the object**, directly and indirectly: what would be dropped with it, what would lose
  columns, which tables would be changed, and what may stop working.
- **The exact SQL** that will run.

On PostgreSQL and CockroachDB you can tick **CASCADE** to drop the dependents too. Without it the server refuses
the drop while something depends on the object, and nothing changes. SQLite has no `CASCADE`: SaveSlot lists the
views that would break and the triggers that go with a table.

On a large CockroachDB database the list can take a few seconds per schema to load.

## Before anything runs

- A **read-only** connection cannot drop anything.
- A connection tagged **production**, or one whose guard rails ask for confirmation, needs a tick in a
  confirmation box. Guard rails set to block drops stop it.
- If you have unsaved changes in the data editor, apply or discard them first.

## When it runs, and when it fails

The statement you saw is the statement that runs, and it is recorded in history. **Stop** cancels it. Once the
drop succeeds, tabs showing anything it removed close.

- On PostgreSQL and SQLite the change runs in a transaction: if it fails, nothing changes.
- CockroachDB cannot undo a schema change in a transaction in all cases, so SaveSlot does not rely on one there.
- If the connection is lost at the last moment, or CockroachDB reports that a change failed after committing,
  SaveSlot cannot know what happened. It does not retry. It reads the schema again and tells you; check what is
  there before running anything else.

## New and modified tables

Right-click a schema and choose **New table…**, or right-click a table and choose **Modify table…** (also on the
table's Structure tab).

The form has a section each for columns, keys, foreign keys, checks, indexes and the table comment. Below it are
the statements that would run, updated as you type. Anything that would delete data is marked **Careful**.

- **Renaming** a column or the table keeps its data. Renames run before the other changes.
- **Reordering** columns is offered for new tables on every engine, and for existing tables on SQLite, where
  SaveSlot rebuilds the table to do it.
- On **SQLite**, changes that `ALTER TABLE` cannot make are done by rebuilding the table: a new table is created,
  the rows are copied, and the old one is replaced. Views and triggers that use it are created again. A rename
  cannot be combined with a rebuild when views or triggers use the table: rename first, then make the other change.
- On **CockroachDB**, a table used by a view or trigger cannot be renamed.
- Where a view has to be dropped and created again, the form says so: its grants and owner are not kept.

**Execute** reads the table again first. If it changed on the server while the form was open, nothing runs; your
edits are moved onto the new version and the form lists what changed. Check the statements and run again.

**Copy SQL** copies the statements, and **Open in console** puts them in a new query tab. Read-only connections
cannot execute. Production connections need the confirmation box. Modify table is not opened while you have pending
data edits.

The form does not edit triggers, rules, policies, grants, partitioning or storage options.
