# ADR-067: DDL files are read by a statement applier over tokens, not by the CST

- **Status:** Accepted (Phase 14n).

## Context

Schema compare needs a model from `.sql` files. `saveslot-sql`'s CST keeps the tails of `CREATE`, `ALTER`, `COMMENT` and `GRANT` loose (options, actions and bodies are not structured), which is right for an editor and not enough to build a model.

## Decision

1. **`saveslot_schema::read_ddl` walks tokens** (`saveslot_core::sql::tokenize`) and applies one statement at a time to a `SchemaModel`, splitting files with the script splitter so reports carry lines. No new crate dependency, and the grammar is not extended.
2. **Its target is what SaveSlot's generator writes**, plus common short forms (`serial`, inline `REFERENCES`, unnamed constraints, which get the server's names).
3. **Text is kept as written** (defaults, checks, views, routines, triggers); the diff engine's normalisation decides equality. Hand-written files that spell an expression differently from the server can therefore show a difference that is none. One exception: CockroachDB's `INT` and `INTEGER`, and arrays of them, are read as 8 bytes, as the server does. A DDL folder data source (ADR-097) is built by the same reader, which also says which file and line create each object.
4. **Everything not understood is reported** with file, line and statement. Data, settings and transaction statements are reported as skipped.
5. **View and trigger dependencies** come from the names in their text, for the order of the migration.
6. **Proof:** property tests read the generator's script of random schemas of each engine and require an empty diff, with no server.

## Consequences

Not read: comments on schemas, indexes and constraints; partitions with their own column list; views with a column list; `LIKE`, CockroachDB inline `INDEX` and `FAMILY`; aggregates, operators and foreign objects.
