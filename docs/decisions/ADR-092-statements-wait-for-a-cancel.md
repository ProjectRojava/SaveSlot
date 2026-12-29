# ADR-092: Statements wait until a cancel has finished

- **Status:** Accepted (v0.9). Extended by ADR-099: on CockroachDB the close of the cancel connection proves nothing.

## Context

A cancel names a connection, not a statement: PostgreSQL's cancel request, `KILL QUERY` and `sqlite3_interrupt` stop whatever is running when they arrive. The data grid cancelled a slow sort in the background and accepted the next filter at once, so the cancel could stop the filter.

Waiting for the request to be sent is not enough. `tokio_postgres` returns when the request is written, but the server signals the session a moment later.

## Decision

1. **While a cancel is in progress, the session does not queue new statements.** They wait in `SessionHandle::send` until it ends. This is in the driver, so no caller can forget it.
2. **A PostgreSQL cancel ends when the server closes the cancel connection**, which it does after signalling the session (`libpq`'s `PQcancel` waits for the same thing). The wait is at most 2 seconds, because a proxy may keep its side open.
3. The cancel goes to the address the session is connected to, not to the host name again, which could resolve to another server.
4. `cancel_in_background` holds statements back from the moment it is called. The UI uses it instead of spawning `cancel_until_idle`, which would start later.

## Consequences

- A statement sent during a cancel starts slightly later: usually a few milliseconds, at most the cancel's own time limit (10 to 15 seconds) if the server does not react.
- Statements already queued when the cancel starts are not held back.
- Over a Unix socket the server's close is not awaited (`tokio_postgres` does not expose that connection), so a small chance of the old behaviour remains there.
