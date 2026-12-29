# Recording a PL/pgSQL run (Phase 17l): design

Status: approved by the owner on 2026-12-27 and built as described; the report below is as built. Plan: `docs/superpowers/plans/2026-12-27-routine-recording.md`.

## Intent

See what a PL/pgSQL function did, line by line, with the values it had: which branch it took, when a variable changed, who called whom. It has to work on the servers people have, hosted ones included, and it must not change their data.

**Goals**

- Record one run of a function, procedure or trigger function on PostgreSQL, then step through it forwards and backwards with breakpoints, variables and the call stack.
- Nothing to install on the server.
- Nothing the run does to the database stays.

**Non-goals**

- Pausing a running function, or changing a variable during the run.
- Recording another application's calls.
- CockroachDB, MySQL and MariaDB routines, SQL-language functions, `DO` blocks.
- Saving a recording to a file, or keeping it after its tab is closed.

**What would make it a failure:** a changed copy of a function left on a server; a run that keeps its changes; a replay that shows a wrong line, value or caller.

## Approaches

| | What it is | Trade-off |
|---|---|---|
| **Record and replay (chosen by the owner, 2026-12-27)** | Run a copy that reports each step, in a transaction that is rolled back; step through the report | Works on any PostgreSQL SaveSlot supports (14 and newer) where the user owns the function; shows records; steps back. No live pause |
| `pldbgapi` | The server extension, with a target and a proxy session | Live pause and setting variables. Needs 1.11, a preload, a restart and grants; most hosted services lack it; shows no records; no step out; a paused run keeps its locks, cannot be cancelled the normal way, and runs on if the debugger is lost |
| Both | Two engines behind one screen | Twice the work, for few more users |

## How a run is recorded

On a connection of its own, never a console's:

1. `BEGIN`.
2. For each routine to record: `CREATE OR REPLACE` with the recorded copy.
3. The statement to run, one only.
4. `ROLLBACK`, always: after success, an error, a cancel or a limit. Then the connection is closed. If SaveSlot or the network dies, the server rolls back by itself. The code has no path to `COMMIT`.

Other sessions never see the copies; they keep calling the original.

**The copy** has a report in front of every statement and at the end of each routine (before its `EXCEPTION`, each later `WHEN` and its `END`). It is put on the statement's own line, so line numbers stay true. A report is

```
RAISE INFO '<mark> %', pg_catalog.json_build_array(<step>, pg_catalog.json_build_array(pg_catalog.left(pg_catalog.to_json("<variable>")::text, 1001), …), …);
```

- `<mark>` is random for each run, so the function's own messages are told apart. Those are shown at the step where they came.
- `INFO` reaches the client whatever `client_min_messages` says, and is not in the server's log by default.
- Only variables in reach at that line are reported. Names are written in quotes, folded as the server folds them; unnamed parameters as `$1`. Values come in groups of 90, because a function takes at most 100 arguments. Trigger functions also report `NEW`, `OLD` and `TG_OP`.
- A report changes neither `FOUND` nor `ROW_COUNT`.

**Who called whom** comes from the context the server sends with each message: the routines on the stack, innermost first. It is matched by the routines' signatures. The words around them are not known, because servers translate them; the ones in front of a caller must be the same as in the report's own line, which keeps out the lines of a quoted statement.

**If the reader does not understand every statement of a body, that routine is not recorded**, and SaveSlot says so. It never guesses where a statement starts.

Tried by hand on PostgreSQL 18.7: nested calls, records, a record without a row, `NEW`/`OLD` on insert, labels, quoted and shadowed names, exception handlers, unnamed parameters, `ROW_COUNT` and `FOUND` after a report, two calls from one line, and the rollback itself.

## Which routines are recorded

The one in the editor, and the PL/pgSQL routines it reaches: those its body names, and the triggers of tables it writes to, and so on from there, at most 50. The start dialog lists them, all ticked. Calls made only through `EXECUTE` are not found; they run, but are stepped over.

A routine can be recorded only if the user may replace it: they own it (or are a member of the owner) and may create in its schema. The others are listed with the reason and are stepped over.

The editor's text is what is recorded, compiled or not. The others come fresh from the server.

## What people see

**Routine editor:** a **Record run…** button beside **Run**, for PL/pgSQL on PostgreSQL. On a read-only connection it is off and says why. The guard rules for schema changes apply: refused where they refuse, a box to tick where they ask. Production always asks.

**Start dialog**

- The statement to run, which can be changed. It starts as a call with a field for each parameter, taken from the definition on the server. For a trigger function, or one that was never compiled, it starts empty, and the user writes what calls or fires it. Transaction commands are refused.
- The routines to record.
- What a rollback does not undo: sequence numbers, and anything done outside the database (`dblink`, files, HTTP).
- If the server logs `INFO` messages: that the values will be in its log.

**Recording tab**, one per run:

- The source, read-only, with the current line marked. It changes to another routine when stepping into it.
- **Back**, **Over**, **Into**, **Out**, **Next breakpoint**, **Previous breakpoint**, **Record again**, and "Step 7 of 31".
- Breakpoints: a click in the margin or a key. They only steer the replay, so they can be set at any time without another run.
- **Variables** as they are before the line runs; what changed since the step before is marked. Records are shown by field. Values are cut at 1,000 characters, and say so; a record that was cut is shown as text.
- **Call stack**: a click shows that caller's line and variables.
- **Messages** and **Result** (the first page of rows). An error is shown on the line where the run ended.

Everything works by keyboard and is named for screen readers.

**What the steps do:** *Into* goes to the next step. *Over* goes to the next step in this call or a caller. *Out* goes to the next step in the caller. *Back* is *Into* in reverse. A breakpoint on the way stops *Over* and *Out*. At either end the button is off.

## Limits and errors

| Case | What happens |
|---|---|
| 10,000 steps, or 64 MB of values | The run is cancelled; what was recorded is kept, with a line that says so |
| The user cancels | The same. This is also how to look into an endless loop |
| The function fails | The recording ends at that line, with the error and its SQLSTATE |
| A procedure that uses `COMMIT` or `ROLLBACK` | The start dialog refuses it if it is in the body; otherwise the server's error is explained |
| Nothing was reached (a `STRICT` function given NULL, a trigger that did not fire) | "The run ended without entering the function" |
| The server refuses a copy | Nothing runs; the routine and the server's reason are named |
| The connection breaks | What was recorded is kept; SaveSlot says that the server undoes the run |
| Checks that wait for the commit (deferred constraints and triggers) | Do not run; the guide says so |

## Safety

- One statement, on its own connection, inside a transaction that only rolls back.
- Values are kept in memory only: not in history, the log or `saveslot.db`. History records that a run was recorded, with placeholders.
- While it runs, the copy holds what any `CREATE OR REPLACE` holds: someone else compiling the same function waits. The run holds the locks of its own writes until the rollback, as a normal run would until its commit.

## Where it lives

- `saveslot-lang`: the steps of a body and the variables in reach at each; the recorded copy. Pure.
- `saveslot-core`: the recording: reading reports, the call stack, the stepping rules, the limits. Pure.
- `saveslot-pg`: the run: its connection, messages as they arrive, cancel, rollback.
- `saveslot-app`: the start dialog and the recording tab.

No new dependency. It is offered where the engine has both routines and DDL that rolls back, so there is no check on the engine's name.

## Proof

- **Property tests:** in the copy, taking the reports out gives the original text back, and every statement keeps its line; stepping *Into* and then *Back* returns to the same step; *Over* never ends in a deeper call unless a breakpoint is there.
- **On PostgreSQL:** every case in "Tried by hand" as a test; a recorded function returns what the original returns; after success, error, cancel, limit and a killed connection, the function's text and the data are unchanged and no session is left; a plain user who does not own a nested routine.
- **UI:** the dialog, stepping, breakpoints, the stack, a changed value, the error line, read-only and production connections.
- **In a window**, by looking.

## Documents

ADR-106 (record instead of `pldbgapi`; spike S25 closed as not needed). `docs/user/routines.md` gets "Record a run". The phase document's goal and acceptance change from "a breakpoint stops the run" to "a breakpoint stops the replay"; the roadmap's DBG-1 line changes with it.

## Left to the builder

Names of types and files, the layout's exact sizes, icons, the default keys (they must not clash in any preset), how the reader finds the routines a body reaches, and how reports are batched to the UI.
