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
