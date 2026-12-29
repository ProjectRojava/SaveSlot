# ADR-099: A CockroachDB cancel can arrive after its connection closed

- **Status:** Accepted (v0.10). Extends ADR-092.

## Context

ADR-092 ends a cancel when the server closes the cancel connection. That holds for PostgreSQL. CockroachDB closes the connection first and cancels afterwards, in a task of its own, so that a client that has not logged in learns nothing from the time it takes (`PreServeCancel` in `pkg/server/tenant.go`; the same in v24.3, v25.2 and the main branch).

Measured without SaveSlot, over the plain protocol: cancel an idle session, wait for the close, run a statement.

| Server | Idle server | Kept busy by 8 clients |
|---|---|---|
| CockroachDB v26.4.3 | 0 of 2,000 statements cancelled | 37 of 2,000 |
| PostgreSQL 18 | 0 of 2,000 | 0 of 2,000 |

With 32 clients, a cancel took effect up to 30 ms after the close. Nothing in the protocol says when it has.

## Decision

On CockroachDB:

1. **An idle session is sent no cancel.** There is nothing to stop. The exception is a statement whose caller stopped waiting for it (`query_timeout`): the session is idle, the server is not.
2. **A cancel is used up when a statement ends with 57014**, because one request stops one statement. The next statement starts at once. This is the usual case.
3. **After a cancel that nothing used up, the next statement waits** until 500 ms after the cancel connection closed. A cancel that arrives in that time finds nothing to stop. This happens when the statement ended by itself just then, or when the cancel had to be sent again.
4. **The session's actor waits, not the caller.** This also covers a statement timeout. The session counts as busy meanwhile, so a statement that is waiting can itself be cancelled.

PostgreSQL, SQLite, MySQL and MariaDB keep ADR-092 as it is. `KILL QUERY` answers after it has acted: in 1,100 statements that ended around the moment of the kill, no next statement was hit.

## What is guaranteed

- After a cancel that stopped its statement, or on an idle session, no statement sent later can be hit. Statements queued before the cancel are not held back, as in ADR-092.
- In the case of point 3 this is a limit of the server: a cancel that takes effect more than 500 ms after the close can still stop the next statement. That statement then fails as cancelled. SaveSlot does not run it again, because it may have written data.
- CockroachDB can give two sessions opened at the same instant the same cancel key (v26.4.3, measured 2026-12-27: 6 pairs in 12,000 sessions opened 48 or 100 at a time, none in 1,200 opened up to 16 at a time). A cancel of one then stops the statement of the other. The client cannot tell and cannot ask for another key.

## Rejected

- **`CANCEL QUERY` with the id of the query.** It names the statement, so it can never hit another one. It needs a second login for each cancel, with a password kept for it or a token that may have expired, and the id must first be read from every node. Cancelling would fail more often, and falling back to the cancel request brings the problem back.
- **Always wait after a cancel.** Every filter applied after stopping a slow sort would start half a second later.
- **A decoy statement that takes the late cancel.** It shows nothing when the cancel was lost, and it would abort an open transaction.
