# ADR-079: Operation timings

Status: accepted. §2 and §6 amended by ADR-080 (action timings).

## Context

The owner asked for the execution time of every operation that talks to the database to be logged and shown in the status bar. Until now only console statements and grid page fetches were timed, each in its own place (`perf::record`, the console's results, the grid's status line). Exports, imports, applying changes, schema loads and connecting were not timed at all.

## Decisions

1. **Timed at the session handle.** Every database operation goes through a `SessionHandle` method that queues one command on the session's actor (PostgreSQL, CockroachDB and SQLite alike). Each such method times its command from queueing to answer. Streams and loads are timed to their end, and connecting is timed in `SessionHandle::connect`. Timing at each feature's call site was rejected: dozens of places, and a new feature would silently go untimed.
2. **Wall-clock, as felt.** The time includes waiting in the session's queue behind earlier commands, because that is what the user waits for.
3. **A sink on the runtime.** `DriverRuntime::set_timing_sink` takes a callback, and sessions copy it when they connect. `saveslot-pg` therefore knows nothing of the app, and sessions opened before the call are not timed.
4. **No values.** A record carries a kind (`OpKind`), the profile's name, a target that is either a label set by the caller (a table or schema name) or the statement's first keyword, the time, and success. Statement text, bind parameters and row data never reach a record. `first_keyword` returns nothing for a statement that starts with a literal.
5. **Labels, not new commands.** Callers that know better name their operations with `SessionHandle::labelled(kind, target)`. An operation made of several statements is one record: page fetches (`PageFetch`, `schema.table`) and introspection (`SchemaLoad`) time the whole run with `as_one`, and the statements inside run on an `untimed` clone. Otherwise a connect's model load (a dozen catalog queries per schema) would fill the log. Unlabelled commands are named after the command: `Exec` is a statement, `Query` and `Params` are queries, and so on.
6. **Background work stays out of the way.** `SessionHandle::background()` marks a clone's records as background. Latency pings, the timed schema re-check (`schema_refresh_minutes`), the administration tab's auto-refresh and grid pages fetched ahead of the view are background. They are logged, but the status bar item always shows the newest foreground operation.
7. **In memory only.** The app keeps the newest 200 records (`OpLog`) and clears them on quit. Nothing is written to `saveslot.db`. Query history remains the persistent record of SQL the user ran. The sink files records in a shared inbox and rings a one-shot doorbell, so a burst of operations costs one redraw and an idle app waits on nothing.

## Consequences

- Every new `SessionHandle` method must go through `timed` (or carry a `Timer`), or its operations will be missing from the log.
- A call the caller abandons (a superseded page fetch, a dropped stream) is logged as failed.
