# ADR-026: Guard rails: asking before risky statements, and read-only enforcement

- **Status:** Accepted. Phase 11f.

## Context
SaveSlot's promise is that nothing reaches a database without the user knowing. Edits in the grid already go through a review
step; statements typed in the editor did not. A forgotten `WHERE` on a production connection is the classic accident, and a
read-only profile relied on one server setting (`default_transaction_read_only`) that the session itself can switch off.

## Decision
- **Every run is classified before anything is sent.** The query tab classifies the whole script up front
  (`saveslot-lang::guard_statement`, built on ADR-025), so a script is accepted, asked about or refused as a unit. A refused
  script sends nothing, not even the harmless statements before the bad one.
- **Nine guard classes**, finer than the statement classes of ADR-025: `read`, `transaction`, `session`, `write-bounded`,
  `write-unbounded`, `ddl`, `truncate`, `drop`, `unknown`. Each is `allow`, `confirm` or `block` per environment tag
  (`prod`, `staging`, `dev`, `other` for untagged and custom-coloured connections). Reads and transaction control are always
  allowed.
- **Defaults:** production confirms `write-unbounded`, `ddl`, `truncate`, `drop` and `unknown`; everything else allows.
  Overrides live in the `[guard]` table of `settings.toml` (`prod-ddl = "block"`), edited in the file; unknown keys and values
  are dropped when the file is loaded. A tag with no rule behaves as before this phase.
- **Unknown is a write.** A statement the parser does not know (`CALL`, `DO`, `COPY … FROM`, `EXPLAIN ANALYZE`, unrecognised
  psql commands) asks like a destructive one. **Function calls are not analysed:** `SELECT f()` is a read even when `f` writes.
  Both are deliberate: the alternative is guessing, and a wrong guess in the quiet direction is the harmful one.
- **Read-only profiles refuse in the app, before `BEGIN`.** Refused: writes, DDL, unknown statements, `BEGIN READ WRITE`,
  `SET TRANSACTION … READ WRITE`, `SET` of anything that is not a harmless display or timeout setting (the setting
  `default_transaction_read_only` itself is the point), `PRAGMA name = x` / `PRAGMA name(x)` and `ATTACH`. Allowed: reads,
  `SHOW`, `SET search_path` and the like, transaction control. The server setting stays on as the first layer; this is the
  second, and it gives a clear message instead of a server error. The check lives in the app's run pipeline, not in the
  driver, so `saveslot-pg` does not depend on the language crate.
- **Dry run** ("Run in transaction and roll back"): `BEGIN`, the statements, then `ROLLBACK` in every case: after an error,
  after a cancel (the cancel path is the usual one, `cancel_until_idle`), after success. If the rollback itself fails the
  session is closed, which makes the server discard the transaction. A dry run needs a session with no open transaction and a
  script without `BEGIN`/`COMMIT`/`ROLLBACK`; otherwise it is refused. A dry run needs no confirmation: it cannot change
  anything the rule would ask about.
  Caveats, shown in the user doc: sequences advance and are not rolled back; `NOTIFY` is discarded but triggers and functions
  with side effects outside the transaction (`dblink`, `COPY … PROGRAM`, advisory locks released late, calls to other systems)
  still happen; some statements cannot run in a transaction (`CREATE INDEX CONCURRENTLY`, `VACUUM`, `CREATE DATABASE`) and
  fail; CockroachDB limits schema changes inside transactions; a long dry run holds locks until it ends.
- **Precise invalidation after DDL.** A successful DDL statement reports the schemas it touched (`ddl_schemas`): qualified
  names by their schema, unqualified ones by the engine's default schema until a `SET search_path` has run in that tab.
  Schema-level objects (`SCHEMA`, `DATABASE`, `EXTENSION`, roles, …) and statements with no target report none, and the whole
  database is marked stale as before. Only the named schemas' relation lists are marked stale; the model reload reads only
  schemas whose fingerprint changed.

## Consequences
- A connection tagged production now asks before a bare `DELETE`/`UPDATE`, `TRUNCATE`, `DROP`, DDL and anything unknown. Users
  who find that too noisy relax a rule in `settings.toml` rather than lose the default.
- The classification is per run, from text: a statement that changes meaning at run time (`EXECUTE`, dynamic SQL in `DO`,
  `search_path` tricks) is `unknown` or classified as written. This is a safety net for accidents, not a security boundary;
  for that, use a role without the privileges.
- Sessions other than the query tab (the data grid's edit/apply path) keep their own, stricter review and read-only handling.
