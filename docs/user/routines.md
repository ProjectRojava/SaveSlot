# Functions, procedures, triggers and rules

Edit and compile stored code on the server. PostgreSQL and CockroachDB have functions, procedures
and triggers; PostgreSQL also has rules; SQLite has triggers.

## Open the editor

- Right-click a function, procedure, trigger or rule and choose **Edit…**, or press **Edit…** above its source (which double-click, Enter and Search everywhere open).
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

## Record a run

On PostgreSQL you can record a run of a PL/pgSQL function, procedure or trigger function, and then
step through it line by line, forwards and backwards. Nothing has to be installed on the server.
You must own the function, or be a member of the role that does.

SaveSlot runs a copy of the function that reports each step, on a connection of its own, and undoes
everything at the end. The function on the server stays as it is.

1. Open the function and choose **Record run…**. The text in the editor is what runs, compiled or not.
2. Fill in the values. You can change the statement; for a trigger function, write the statement
   that fires it.
3. Under **Routines to record** are the functions and triggers it calls. Untick those you want to
   step over. Some cannot be recorded, and the list says why.
4. Choose **Record**. On a production connection, tick the box first.

A statement that your [guard rules](guard-rails.md) block cannot be recorded, because it really runs until
it is undone. A rule that only asks does not stop it.

| Button | Goes to |
|---|---|
| **Into** | the next step, also inside a function that is called |
| **Over** | the next step of this function |
| **Out** | the next step of the caller |
| **Back** | the step before |
| **Next breakpoint**, **Previous breakpoint** | the next or previous line with a breakpoint |
| **Record again** | the start dialog, filled in as before. The new run opens in a tab of its own, with a number |

The keys are in [All shortcuts](customization.md#all-shortcuts), under Recording. Click in the margin to set or
remove a breakpoint. A breakpoint on the way also stops **Over** and **Out**. Beside a line without a statement, a
click sets the breakpoint of the next statement.

Tab goes to the variables, the call stack and the messages; the arrow keys, Page Up, Page Down,
Home and End scroll them.

**Messages** lists what the run sent, each with its step. One marked *later* is sent after the step you are at. Click a
message to go to its step.

**Variables** shows the values before the line runs, and marks what changed since the step before. Values
are cut at 1,000 characters. In **Call stack**, choose a caller to see its line and variables. If the function
fails, the error is at the line where it stopped.

A loop is one step, followed by the steps inside it each time round. To look into an endless loop, record it and choose
**Cancel**: what ran until then is kept. A run stops by itself after 10,000 steps or 64 MB of values.

What to know:

- **Not undone:** sequence numbers that were used, and anything done outside the database, such as `dblink`,
  files or web requests.
- **Not run:** checks and triggers that wait for the commit (`DEFERRED`).
- **Stepped over:** functions called only through `EXECUTE`, an operator, a column default or a view, and
  anything not in PL/pgSQL.
- A function that uses `COMMIT` or `ROLLBACK` cannot be recorded, nor can one with a line that SaveSlot does not
  understand.
- While it runs, the run holds its locks as any run does, and nobody else can compile the function.
- Values are kept in memory until you close the tab. The query history has the statement without them. If the
  server writes such messages to its log, the start dialog says so.

## Earlier versions

SaveSlot keeps the last 30 texts you compiled for each object on this computer. **Earlier
versions** puts one back in the editor; compile it to apply it. Functions that share a name share
this list. Text you have not compiled is marked, and closing the tab or quitting asks first.

## Checking PL/pgSQL

In a PL/pgSQL function, procedure or `DO` block, SaveSlot reads the body before you compile. It underlines a missing `END`, `THEN`, `LOOP` or `;`, a name that is not a parameter, variable or column, a variable that has the same name as a column used in a query (PostgreSQL stops with "column reference is ambiguous"; qualify one of them), and variables or parameters that are never used (names starting with `_` are skipped). Keywords and variables are coloured, blocks and loops fold, and variables are offered by completion. Embedded SQL is analysed against the loaded model; temporary tables the body creates are not reported.

On CockroachDB these are flagged as not supported (checked against v26.4): `PERFORM`, `EXECUTE`, `FOREACH`, `GET DIAGNOSTICS`, `CASE` statements and `FOR … IN <query>` loops.
