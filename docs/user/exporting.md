# Exporting data

Export a table, a query result, or the rows already on screen.

## Where

- **Table data tab → Export…** (Ctrl/Cmd+Shift+E) exports the table with the columns, filter and sort the grid currently shows, not just the loaded page.
- **Schema tree → right-click a table or view → Export…** exports all rows.
- **Query result → Export…** runs the statement again without the row limit, so a truncated result can be exported in full. Only one statement that returns rows can be exported.
- **Query result → Copy as CSV / Copy as JSON** (buttons in the footer under the result) copies just the rows already loaded in the grid; nothing is re-queried.

## Options

- **CSV:** delimiter (comma, semicolon, tab, pipe), header row, how NULL is written (empty, `NULL`, or your own text), quote every field, CRLF line endings, UTF-8 BOM (turn this on for Excel).
  With NULL written as empty, an empty string is written as `""` so the two can be told apart.
- **JSON / NDJSON:** all values are strings by default. "Typed values" writes numbers and booleans as JSON numbers/booleans and embeds `json`/`jsonb` columns as JSON; anything that doesn't fit stays a string.
- **CockroachDB:** "Consistent snapshot, slightly stale" reads from a follower replica so a long export doesn't fight busy writers.

## While it runs

An export uses its own connection, so browsing stays responsive. The status bar shows **N exports running**; click it for rows, size, speed and elapsed time, with **Cancel**, and **Show in folder** when done.
The file is written as `<name>.partial` and renamed when it finishes. Cancelling or a failure removes it and never touches an existing file with the same name. Two exports can run at once. Quitting with an export running asks first.

Exports are read-only (the connection is in a read-only transaction) and ignore the statement timeout from your settings. They do not include grid edits you have not applied.

## Background tasks

Exports run as background tasks. At most two run at once; more wait in the queue ("Waiting for a free slot") and start by themselves.
The status bar shows how many tasks are active and their combined progress; click it to open **Background tasks**, which lists queued, running and the last 50 finished tasks with rows, speed and time, and has **Cancel** and **Show in folder**.
Quitting while tasks are active lists them and asks: **Cancel all and quit** or **Keep running**.

## Services

Click the session count in the status bar to open **Services**: every open session with its state (Idle, Busy, In transaction, Transaction failed, Broken). **Cancel** interrupts a running statement, **Reconnect** appears when the connection is lost.
With a console active you can **Attach** it to another console's session: both then share one transaction (they show "Shared session"). **Detach** gives the console its own session again. Closing the console that owns a shared session hands the session to the next console.
