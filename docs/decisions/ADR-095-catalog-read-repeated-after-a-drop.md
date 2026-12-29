# ADR-095: A catalog read is repeated when an object was dropped while it ran

- **Status:** Accepted (v0.9).

## Context

PostgreSQL functions such as `pg_get_indexdef` look at the live catalog, not at the snapshot of the query that calls them. When a table is dropped after the query listed its index and before the function opened it, the server fails the whole query with an internal error: `XX000`, `could not open relation with OID …`. One dropped table made the read of its whole schema fail.

CockroachDB has the same gap for functions: its catalog can still list one that is being dropped, and `pg_get_functiondef` and its relatives then fail the query with `42883`, `function "f" is being dropped`. The session that dropped the function can meet it too, in a read right after the drop.

SQL cannot avoid this: there is no variant of these functions that skips a missing object, and locking every table first would block other users.

## Decision

1. **A model query that fails this way is sent again**, at most eight times in all. The new attempt has a new snapshot, which no longer lists the dropped object.
   Before each new attempt the server waits (`pg_sleep`), 10 ms at first and then longer, a little over a second in all (2026-12-28). CockroachDB lists a function until its drop is on disk. On a server with a slow disk that outlasted five attempts without a pause, about 30 ms.
2. The error is recognised by its SQLSTATE and the start of its text (`could not open relation with OID `, `cache lookup failed for `). `XX000` alone covers every internal error. On CockroachDB it is `42883` with a text that ends in ` is being dropped`; `42883` alone also means a function that never existed. Neither server translates these texts.
3. **Never inside a transaction**: the error has aborted it, so the original error is returned.

This does not loosen the rule for writes, where only `40001` is retried: these queries only read the catalog.

## Consequences

- An object listed by an earlier query of the same read may already be gone. The schema's fingerprint is taken first, so the next check sees the difference and reads the schema again.
- A damaged catalog raises the same error every time. It is reported after the eighth attempt, a second or two later.
