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

## Checking PL/pgSQL

In a PL/pgSQL function, procedure or `DO` block, SaveSlot reads the body before you compile. It underlines a missing `END`, `THEN`, `LOOP` or `;`, a name that is not a parameter, variable or column, a variable that has the same name as a column used in a query (PostgreSQL stops with "column reference is ambiguous"; qualify one of them), and variables or parameters that are never used (names starting with `_` are skipped). Keywords and variables are coloured, blocks and loops fold, and variables are offered by completion. Embedded SQL is analysed against the loaded model; temporary tables the body creates are not reported.

On CockroachDB these are flagged as not supported (checked against v26.4): `PERFORM`, `EXECUTE`, `FOREACH`, `GET DIAGNOSTICS`, `CASE` statements and `FOR … IN <query>` loops.
