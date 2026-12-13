# Functions, procedures, triggers and rules

Edit and compile stored code on the server. PostgreSQL and CockroachDB have functions, procedures
and triggers; PostgreSQL also has rules; SQLite has triggers.

## Open the editor

- Right-click a function, procedure, trigger or rule and choose **Edit…**.
- Right-click a schema and choose **New function…** or **New procedure…**.
- Right-click a table and choose **New trigger…** or **New rule…**.

A new object starts from a template. For a new trigger, create its trigger function first and put
its name in the `EXECUTE FUNCTION` line. Opening an existing trigger opens its function in a tab
beside it.

## Compile

**Compile** runs the one `CREATE` statement in the editor, in a transaction. If the server refuses
it, the old definition stays as it was. The error is shown with its line and column, and the
place is underlined, where the server says.

The editor compiles that statement and nothing else: run other statements in a
[query console](sql-editor.md). Changing the arguments of a function makes a second function with the
same name, because that is what the server does; drop the old one if you no longer want it.

Read-only connections cannot compile. Production connections ask you to tick a box first. SQLite
has no `CREATE OR REPLACE`, so an existing trigger is dropped and created again in the same
transaction.

## Run

**Run** opens a console with a call of the function or procedure and asks for its
[parameters](query-parameters.md), typed from the signature. A procedure's `INOUT` and `OUT` values
come back as a result. Trigger functions cannot be called.

## Earlier versions

SaveSlot keeps the last 30 texts you compiled for each object on this computer. **Earlier
versions** puts one back in the editor; compile it to apply it. Functions that share a name share
this list. Text you have not compiled is marked, and closing the tab or quitting asks first.
