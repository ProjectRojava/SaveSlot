# Phase 11d: Parser: DML, DDL, session and dialects

| | |
|---|---|
| **Parent** | [Phase 11](phase-11-language-engine.md) §11.2 (rest) |
| **Depends on** | 11c |
| **Unblocks** | 11e (local objects from DDL), 11f (precise targets), 11m (corpus numbers) |
| **Size** | L |

## Goal

Cover the rest of the statement grammar and the dialect differences. Anything not covered still degrades to `OPAQUE_STMT`, so coverage can grow without blocking execution.

## Work

- [x] **DML:** `INSERT` (`ON CONFLICT`, `OVERRIDING`, `DEFAULT VALUES`, column list), `UPDATE … FROM`, `DELETE … USING`, `MERGE`, `RETURNING`; CRDB `UPSERT`.
- [x] **DDL:** `CREATE/ALTER/DROP` for table (columns, constraints, `LIKE`, partitioning clause as opaque), view, materialized view, index, sequence, schema, type, domain, function/procedure (body kept as an opaque string until Phase 15), trigger, extension; `COMMENT ON`; `GRANT/REVOKE`; `TRUNCATE`.
- [x] **Transaction and session:** `BEGIN/START`, `COMMIT`, `ROLLBACK [TO]`, `SAVEPOINT`, `RELEASE`, `SET`, `RESET`, `SHOW`.
- [x] **CockroachDB:** `SHOW …` family, hash-sharded and inverted index syntax, `ALTER … CONFIGURE ZONE`, regions, `CREATE CHANGEFEED`, `BACKUP/RESTORE`.
- [x] **SQLite:** `PRAGMA`, `ATTACH/DETACH`, `INSERT OR …`, `WITHOUT ROWID`, `STRICT`, `ROWID` aliases, `IIF`, `GLOB`; SQLite-specific quoting (`` `x` ``, `[x]`) behind the dialect flag.
- [x] Dialect feature-flag test matrix: the same text parsed under each dialect gives the expected differences.
- [x] Typed AST for the new statements, including accessors for "target relation(s)" (used by 11f and 11e).

## Tests

- Per-feature fixtures per dialect; recovery cases for half-typed `INSERT INTO t (`, `UPDATE t SET`, `CREATE TABLE t (`.
- Opaque fallback test: unknown statement is `OPAQUE_STMT` with correct range and no errors.

## Acceptance

1. Each listed statement parses to a typed node in its fixtures.
2. Unknown vendor statements never produce `ERROR` nodes at statement level.
3. Target-relation accessors return the right names for DML and DDL fixtures.

## Implementation notes

See the amendment in [ADR-022](../../decisions/ADR-022-parser-architecture.md). In short: DML has a full grammar; DDL, session and dialect statements have a structured head (kind, `TARGET_REF`s, column definitions) and a loose tail.

Known gaps (each is parsed loosely or as `OPAQUE_STMT`, never a false error):

- Options inside `ALTER` actions, `CREATE` option lists and constraint bodies are not modelled; `ALTER … drop column` with nothing after it is not reported.
- `EXPLAIN`, `COPY`, `VACUUM`, `ANALYZE`, `CALL`, `DO`, `LOCK`, `PREPARE`/`EXECUTE`, `LISTEN` are `OPAQUE_STMT`.
- Partition names and `PARTITION OF` parents are not targets; `GRANT ALL … IN SCHEMA` does not record the schema.
- `CREATE TABLE` columns are split by commas and parentheses, so a column named like a table-constraint keyword (`index`, `like`, `family`) is read as a constraint.
- CockroachDB `CREATE CHANGEFEED … AS SELECT` and SQLite `INDEXED BY`, `LIMIT a, b` are not parsed.
