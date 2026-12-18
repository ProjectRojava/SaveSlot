# Operation timings in the status bar: design

Approved in conversation on 2026-12-17.

## Intent

Every operation that talks to the database is timed, logged, and the latest one is shown in the
status bar. The user can see at a glance how long the last thing took, and look back over the
current session when something felt slow.

## Goals

- Time every database operation: statements (console and grid), page fetches, applying changes,
  schema changes, schema and object loads, streams (export, data search), loads (import), SQLite
  jobs, latency pings, and connecting.
- A status bar item showing the latest user-facing operation and its time.
- A popover from that item listing the last 200 operations, newest first, with a Clear button.
- Every record also goes to the debug log (as `perf::record` does today).

## Non-goals

- Saving the log to disk (`saveslot.db`) or across restarts.
- Charts, statistics, or a Settings switch.
- App-only work (formatting, diagrams, file opening).
- Changing query history, the console's own timings, or the `--perf` summary.

## Anti-goals

- Any statement text with values, bind parameters or row data in a record. A record carries a
  label and the statement's first keyword only.
- Timing that adds work on the GPUI main thread per row or per batch.
- Background chatter (latency pings, schema re-checks, prefetches) taking over the status bar
  item.

## Constraints

- `saveslot-pg` cannot depend on the app. The timing sink is a callback the app installs.
- The app must not depend on tokio (`check-deps.sh`); records cross threads over
  `futures-channel` (already a dependency).
- Durations are wall-clock as the user feels them: from the moment the command is queued to its
  answer (for streams and loads, to their end).

## Approaches

1. **Time at the session command queue (chosen).** Every `SessionHandle` command goes through one
   `mpsc` queue served by the actor (PostgreSQL/CockroachDB and SQLite alike). Stamp the command
   when queued, record when it completes. Covers everything in goal 1 except connecting, which
   gets one hook in `SessionHandle::connect`. Callers that want a friendly name ("Page fetch",
   "Schema load") label their handle clone; unlabelled commands fall back to the command kind.
2. **Time at each feature call site.** Precise names, but dozens of call sites, and new features
   silently go untimed. Rejected: "every process" would drift out of true.
3. **Parse the debug log.** No structure, no failure flag, nothing for the popover. Rejected.

Storage was chosen separately: in memory, last 200, cleared on quit (option A), over a persisted
store (B) or log-file only (C).

## Decided

- Scope: anything that talks to the database (option A of the scope question).
- Storage: in-memory ring of 200 entries, Clear button, nothing on disk.
- Status bar item on the right, before CPU and memory: `⏱ <label> · <time>`. Hover for what it
  means; click for the popover.
- Popover rows: time of day, label, connection, short target (table or first SQL keyword), duration.
  Operations of 1 s or more in amber, failed ones in red.
- Background work (pings, schema re-checks, grid prefetch) is logged but does not replace the
  status bar item.

## Left to the builder

- The exact record type and where the callback lives (`DriverRuntime` is the likely home, since
  every session is spawned from it).
- How a handle clone carries its label and whether it is "background".
- How records reach GPUI (a channel drained by a `cx.spawn` loop into a global entity).
- An ADR for the timing hook and its no-values rule; a user doc update in
  `docs/user/interface.md`; a `CHANGELOG.md` entry.
