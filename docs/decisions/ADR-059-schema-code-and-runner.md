# ADR-059: Where schema code lives, and how schema changes run

- **Status:** Accepted (Phase 14a, after spike S26).

## Context

The diff engine and DDL generators need the object model and the SQL parser and formatter. `saveslot-model` cannot use the formatter in `saveslot-lang`, which depends on it. The driver (`saveslot-pg`) must run what the generators produce, and may not depend on them. Spike S26 showed CockroachDB has no reliable transactional DDL.

## Decision

1. **New pure crate `saveslot-schema`** → `saveslot-model`, `saveslot-lang`, `saveslot-sql`, `saveslot-core`. It holds the diff engine (14d), the DDL generators (14e onwards) and the DDL-to-model builder (14n). No I/O, no UI.
2. **The statement type lives in `saveslot-core`** (`schema_change::SchemaStatement`), so the generators can produce it and the driver can run it: SQL, the object it touches, where it runs, and why it is destructive, if it is. It runs inside the change's transaction, before `BEGIN`, after `COMMIT`, or alone.
3. **One runner** (`SessionHandle::run_schema`) for every schema change.
   - It runs exactly the statements that were previewed.
   - With `Capabilities::TRANSACTIONAL_DDL` (PostgreSQL, SQLite) and no `Alone` statement, everything is one transaction, with `Before`/`After` statements around it. A `40001` retries the whole transaction with the bounded backoff of data apply. Once a `Before` statement has run, the `After` statements run even when the change fails.
   - Otherwise (CockroachDB, or `CONCURRENTLY`) statements run one by one in autocommit, stopping at the first error, and the result says how many ran. The UI warns first.
   - `XXA00`, `40003`, "ambiguous" results and a connection lost at or around a commit are `Ambiguous`: never retried, the model is read again, the user is told.
   - A read-only session and a session with a transaction already open are refused before anything is sent.
4. **Capabilities added:** `TRANSACTIONAL_DDL` (PostgreSQL, SQLite) and `DROP_CASCADE` (PostgreSQL, CockroachDB). Others are added with the feature that first needs them.
5. **Drop preview is computed from a fresh read** of every schema of the database, not from the cached model: dependencies are recorded with the dependent's schema, so a partly loaded cache would list too little before a `CASCADE`. SQLite records no view dependencies, so views whose definition names the dropped object are listed as "may stop working".
6. **Existing DDL code** (`describe::format_pg_ddl`, `table_copy::copy_ddl`) stays until 14e, which replaces it with the generator.

## Consequences

- On CockroachDB a multi-statement change can stop half way. The preview says so, and the failure says what already ran.
- The weekly run applies 1,000 random schema pairs on each PostgreSQL version and 100 on each CockroachDB version. Spike S26 estimated about 3 s per pair on CockroachDB; measured, it is about 7 s on a developer machine and up to 17 s on GitHub, so 1,000 would take hours.
- A change CockroachDB is known to refuse is therefore refused by the generator, before anything runs: `ALTER COLUMN … TYPE … USING` on a primary key column (0A000 on 26.4.0 and 26.4.3), and before 26.4 on a column of an index that stays (0A000 on 26.3, found by the weekly run). `RETYPE_INDEXED_COLUMN` says which server it is; a snapshot or folder counts as a current one. SaveSlot does not drop and create the index by itself: a unique index would stop guarding the rows meanwhile, and the user should decide that.
- The runner takes statements, not text, so nothing is re-split or re-generated between preview and run.

## Note (14c)

Details CockroachDB only gives through `SHOW CREATE` are a separate, explicit read (`SessionHandle::read_create_details`), because it is too slow for browsing. DDL generation and compare call it.

## Note (14e)

- `describe::format_pg_ddl` is gone: the PostgreSQL DDL tab reads the schema and `saveslot-schema::ddl_text` writes it. CockroachDB still shows `SHOW CREATE` and SQLite its stored statements, which are the engines' own text.
- `table_copy::copy_ddl` stays in `saveslot-core`, against decision 6. It is load SQL for a copy between engines, with its own mapping of types and its own list of what was left out; the generator works on one engine's model and refuses most engine pairs.
