# ADR-054: Test data is generated in core with built-in values and a seeded generator, and loaded through the import path one table per transaction

- **Status:** Accepted (Phase 13j).

## Context

GR-16 fills a table with realistic rows that respect its types, keys and foreign keys, previews 20 rows, and can fill related tables in foreign-key order. Several choices were open:

- where generation lives;
- whether to depend on the `fake` crate;
- how uniqueness is kept;
- how foreign keys find values;
- how rows reach the server.

## Decision

1. **Generation is pure and in core.** `saveslot-core::test_data` holds the generators, the suggestion of a generator from a column's type (`TypeCategory`) and name, and the `RowGenerator`, which needs no connection. The runner (`saveslot-transfer::generate`) only reads the current maximum of open sequences and samples referenced keys, with SQL built in core.
2. **Built-in values, no `fake` dependency.** The phase plan named `fake` generators. The `fake` crate brings `rand` and large locale tables for a few dozen values. SaveSlot ships short lists (first and last names, cities, countries, streets, companies, words) and formats the rest itself (emails, phones, UUIDs v4, IPs, JSON, bytes). The random numbers come from SplitMix64, which gives the same sequence on every platform for a seed.
3. **Deterministic for a seed.** The dialog picks a seed when it opens. The preview and the run use it, so the preview shows the first rows the run writes.
4. **Uniqueness within the run, by key.** The row generator keeps a set of the values of each key: the primary key, every unique key (composite keys as tuples), and each column ticked unique. A row whose key is taken is generated again, up to 50 times. After that, generation stops with the key's name rather than loading a row the server would refuse. Free text in a unique column gets a run tag and the row number (`-k3x9142`), so it cannot repeat, and the tag makes it unlikely to match an earlier run. Text is cut to the column's length, keeping the suffix whole.
5. **Foreign keys sample existing keys.** Each foreign key draws up to `SAMPLE_KEYS` (10,000) distinct keys of the referenced table. A composite key's columns take the parts of one sampled key together. An empty pool fails before loading for a NOT NULL column, and gives NULL otherwise.
6. **Related tables in foreign-key order.** `with_referenced_tables` follows outgoing foreign keys transitively, plans each referenced table with the suggestions, and orders all of them with a topological sort (`fk_order`; self references are left out, cycles are refused by name). Each table is prepared after the previous one committed, so its pools include the rows just generated.
7. **Loading is the import path.** Rows stream as a `RowSource` into `copy_stream` and a `Loader` (ADR-049 §5): `COPY` on PostgreSQL, batched `INSERT` elsewhere, one transaction per table, stop at the first refused row. A cancel or failure rolls back the current table; earlier tables stay. As for scripts and imports, the run's session has no statement timeout.
8. **Guard rails.** A read-only connection refuses in the dialog and in the runner; a production connection needs a confirmation in the dialog.

## Consequences

- No new dependency, and reproducible previews and tests.
- `CHECK` constraints are not understood. A violating row stops the table's load with the server's message; the user narrows the generator.
- Random unique values can collide with rows already in the table. The run's tag makes that unlikely for text. Sequences continue after the current maximum. A collision fails the table cleanly.
- The uniqueness sets hold every key value of the run in memory, which is why a run is capped at 10M rows per table.

## Measurements

Acceptance (`saveslot-transfer/tests/test_data.rs`, ignored benchmark; Linux on WSL2, release build). The fixture has customers and products (50,000 rows each) and orders and order items (100,000 rows each). Order items have a composite primary key of two foreign keys. All tables were filled with the suggested generators in foreign-key order, with no constraint errors:

| Engine | 300,000 rows into 4 tables |
|---|---|
| SQLite | 0.7 s |
| PostgreSQL | 2.2 s |
| CockroachDB | 7.2 s |
