# ADR-063: The routine editor compiles one definition

- **Status:** Accepted (Phase 14j).

## Context

The editor holds the server's definition of a function, procedure, trigger or rule. It writes to the database, so what it runs must be exactly what is on screen and nothing more. PostgreSQL reports where a compile failed as a character position; CockroachDB as an excerpt of the body with a caret in `DETAIL` (the last of several excerpts).

## Decision

1. **The editor holds the whole `CREATE` statement,** not the body alone: what compiles is what is read. It is rewritten to `CREATE OR REPLACE` on servers.
2. **Compile accepts one statement** that starts `CREATE … FUNCTION|PROCEDURE|TRIGGER|RULE`, split with the engine's own grammar, and runs it through the schema runner (one transaction, never retried after an ambiguous commit). SQLite has no `OR REPLACE`: an existing trigger is dropped and created in that transaction.
3. **Positions** come from, in order: `position`, the caret excerpt of `DETAIL`, `line N` of the context (`saveslot_core::routine`). Without one, only the message is shown.
4. **Run opens a console** with a call whose arguments are `:name::type` parameters, so the parameter dialog (ADR-029) and the result grid are the ones every query uses.
5. **Compiled texts are kept in `saveslot.db`** (30 per object; overloads share a list) until Phase 17's local history. A definition is code, not row data.

## Consequences

- A change of arguments compiles to a second overload; the editor follows the new one and leaves the old.
- A definition that reads the server cannot parse back (an unusual argument list) gets no correct call script; the console shows it for editing before it runs.
