# Phase 15n: Administration decisions; activity and locks

| | |
|---|---|
| **Parent** | [Phase 15](phase-15-insight.md) §15.9 |
| **Depends on** | 15a (S31) |
| **Unblocks** | 15o, 15p, 15q, 15r |
| **Size** | L |

## Goal

Decide how every administration view reads the server, and ship the first two: who is connected and doing what, and who is blocking whom, with cancel and terminate guarded like any other risky action (AD-3, AD-4).

## Work

- [ ] **ADR (next free number): administration views.**
  - New `Capabilities` flags (ADR-017): activity, cancel and terminate, locks, server settings, statement statistics, maintenance, backup and restore. The UI branches on them, never on the engine.
  - Catalog queries live in `saveslot-pg`, per engine, returning typed rows in `saveslot-model` (live data, never cached, like `JobInfo`). CockroachDB queries filter by id where they filter at all.
  - Each view reads on its own session from the profile's pool, so a refresh never waits behind a console; refreshes stop when the view is hidden.
  - Missing privileges: a view says which privilege or role it needs (from S31) instead of an error.
  - Cancel and terminate: always confirmed, naming the session, user and query; refused on read-only profiles; production profiles say so in the confirmation. SaveSlot's own sessions are marked, and terminating the view's own session is not offered.
  - Query text of other sessions is shown but never logged or written to history.
- [ ] **Activity** (AD-3): an **Activity** node per data source (where the capability is set).
  - Columns: PID or session id, user, application, client, state, wait event, transaction and query start, duration, query (truncated; **Open in console** copies it into a new console without running it).
  - Auto-refresh with a selectable interval and pause; filters (hide idle, hide SaveSlot's own, by user or database); sort by duration.
  - Cancel query and terminate session (PostgreSQL `pg_cancel_backend`/`pg_terminate_backend`; CockroachDB `CANCEL QUERY`/`CANCEL SESSION`).
- [ ] **Locks** (AD-4):
  - PostgreSQL: `pg_locks` joined with activity; the blocking chain as a tree from `pg_blocking_pids`, roots first, with the lock mode and the relation.
  - CockroachDB: locks and contention events where S31 found them, in the same tree shape where the data allows, a flat list otherwise.
  - Selecting a blocker offers cancel and terminate as in Activity.

## Tests

- Unit: building the blocking tree from rows, including cycles (deadlocks reported once).
- Integration on PostgreSQL and CockroachDB: two orchestrated sessions, one blocking the other; activity lists both; the lock tree shows the blocker at the root; terminating it unblocks the other. Each test uses its own `phase15_` table and leaves no session behind.
- Integration: a role without the needed privileges sees the message, not an error.
- UI: read-only profiles refuse terminate; production profiles confirm; the view stops refreshing when hidden.

## Acceptance

Parent criterion 5: the activity view shows a blocked query with its blocker on PostgreSQL and CockroachDB, and terminating the blocker after confirmation unblocks it.

## Docs

`docs/user/administration.md`: activity, locks, cancel and terminate, and the privileges each view needs.

## Status

Done: ADR-076, capability flags, Activity and Locks tabs, guarded cancel/terminate, integration and UI tests. Not done: dedicated pool session, stop-when-hidden, unprivileged-role test, user/database filter inputs.
