# ADR-106: PL/pgSQL runs are recorded and replayed, not paused

- **Status:** Accepted (v0.10). Replaces the debugger that ADR-085 left open. Builds on ADR-025 (the PL/pgSQL reader) and ADR-029 (results).

## Context

DBG-1 asked for a PL/pgSQL debugger on `pldbgapi`, a server extension. It needs version 1.11, a preload, a restart and grants. Most hosted services do not have it. It cannot show records or step out, and a paused run keeps its locks. People mostly want to know what a function did: which branch it took, and what the values were.

## Decision

1. **SaveSlot records one run and replays it.** It replaces the routine by a copy that reports every step, runs one statement and rolls back. Breakpoints, stepping, variables and the call stack work on the recording, so they also work backwards. Nothing is installed.
2. **The run can only roll back.** It has a connection of its own. It ends with `ROLLBACK` or by closing the connection, and the code never sends `COMMIT`. The user's statement goes through the extended protocol, where the server itself refuses a second statement. Transaction commands are refused before the run, `PREPARE TRANSACTION` above all, because it would keep the copies.
3. **The copy only adds reports.** They are `RAISE INFO` lines in front of each statement, on the statement's own line, so line numbers stay true. A random mark tells them from the function's own messages. Taking them out gives the original text back (property-tested).
4. **When in doubt, nothing is recorded.** A routine with a statement the reader does not understand is left out, with the reason. So is one that ends the transaction, or that the user may not replace. It then runs as it is and is stepped over.
5. **The call stack comes from the context the server sends,** matched by the routines' signatures. The words around them are translated by the server, so SaveSlot does not know them; it takes the ones in front of a signature from the report's own line and asks for the same in front of a caller's. A line of a quoted statement, which can look like a signature (`next_id() + 2`), does not have them. The first step of a body starts a new call, which tells `f(1) + f(2)` apart.
6. **Values are text** (`to_json`, cut at 1,000 characters), kept in memory only. History has the statement with its placeholders.
7. **Limits:** 50 routines, 10,000 steps, 64 MiB of messages, 1,000 rows of the result.

## Rejected

- **`pldbgapi`.** See above. Spike S25 is closed as not needed.
- **Both.** Two engines behind one screen, for few more users.
- **`plpgsql_check` or its tracer.** Also an extension.
- **Reports with `NOTICE`.** `client_min_messages` can hide them, and the server's log has them by default.
- **Reports in a table.** They would be gone after the rollback, and a read during the run would miss them.
- **Copies under another name.** Calls from other routines and from triggers would not reach them.
- **`to_jsonb`.** It fails on a `json` value with `\u0000`, and the run would fail with it.

## Consequences

- A run cannot be paused, and a variable cannot be changed.
- It works only for routines the user may replace. The name of a routine must be in a body or a trigger to be found; calls through `EXECUTE`, operators, defaults and views are stepped over.
- What a rollback does not undo stays: sequence numbers and anything outside the database. The start dialog says so.
- Deferred constraints and triggers do not run, because there is no commit.
- While it runs, the copy holds the locks of a `CREATE OR REPLACE`, and the run those of its own writes.
- A server that logs `INFO` messages gets the values in its log. The start dialog says so.
- A `CALL` whose result cannot be read as text shows only that it ran; its values are in the last step.
- Offered where the engine has routines and DDL that rolls back, which today is PostgreSQL.
