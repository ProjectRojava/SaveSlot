# ADR-095: A catalog read is repeated when an object was dropped while it ran

- **Status:** Accepted (v0.9).

## Context

PostgreSQL functions such as `pg_get_indexdef` look at the live catalog, not at the snapshot of the query that calls them. When a table is dropped after the query listed its index and before the function opened it, the server fails the whole query with an internal error: `XX000`, `could not open relation with OID …`. One dropped table made the read of its whole schema fail.

SQL cannot avoid this: there is no variant of these functions that skips a missing object, and locking every table first would block other users.

## Decision

1. **A model query that fails this way is sent again**, at most five times in all. The new attempt has a new snapshot, which no longer lists the dropped object.
2. The error is recognised by its SQLSTATE and the start of its text (`could not open relation with OID `, `cache lookup failed for `). `XX000` alone covers every internal error. PostgreSQL does not translate internal errors, so the text is the same in every language.
3. **Never inside a transaction**: the error has aborted it, so the original error is returned.

This does not loosen the rule for writes, where only `40001` is retried: these queries only read the catalog.

## Consequences

- An object listed by an earlier query of the same read may already be gone. The schema's fingerprint is taken first, so the next check sees the difference and reads the schema again.
- A damaged catalog raises the same error every time. It is reported after the fifth attempt.
