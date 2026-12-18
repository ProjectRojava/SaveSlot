# Phase 16d: Object model and introspection

| | |
|---|---|
| **Parent** | [Phase 16](phase-16-mysql-mariadb.md) §16.3 |
| **Depends on** | 16b; ADR-083 (object model mapping) |
| **Unblocks** | 16e, 16h, 16k; completion in 16g |
| **Size** | L |
| **Status** | Implemented in the working tree, not committed and not marked complete. Done: the model (tables, columns, indexes, keys, checks, views, routines, triggers, events, accounts; sources from `SHOW CREATE`), fingerprints with no missed change in the random-DDL check on both flavours, `TableDescription`, the whole-server pipeline, and the 10k-table fixture (`model_mysql_perf.rs`, run on demand): 10,000 tables in 40 databases load at the structure level in 7.9 s on MySQL 8.4 and 10.8 s on MariaDB 11.8 against the 30 s budget, and a second run that finds nothing changed takes 3.2 s and 4.3 s. Before the fix to the key queries MariaDB took 246 s (a join of two `information_schema` tables). Not done: dependency edges between views and tables, partitions and relation sizes (16f); incoming foreign keys from other databases are not looked up; `model_core` and `model_kinds` keep PostgreSQL-shaped snapshots and still skip MySQL; paged reads, applying edits and the enum editor are 16e and 16g. Not verified: PostgreSQL and CockroachDB runs of the shared conformance files I edited (`model.rs`, `object_source.rs`, `Target::schema`); MySQL 5.7 and MySQL below 8.0.16 catalog paths. |

## Goal

The explorer, object search, sources and the cached model work for MySQL and MariaDB the way they do for PostgreSQL, filled from the servers' own catalogs and kept fresh by fingerprints with no false negatives.

## Work

- [ ] **Shape** (ADR-083): one database node per server; MySQL "databases" are schemas under it; `mysql`, `information_schema`, `performance_schema` and `sys` grouped as system schemas and hidden by the usual visibility rules.
- [ ] **Introspection** from `information_schema` in `saveslot-mysql`, into `saveslot-model` kinds:
  - Tables: engine, row format, charset and collation, `AUTO_INCREMENT` value, comment, partitions where present.
  - Columns: type as declared (`ENUM`/`SET` labels through `saveslot-lang::allowed`), unsigned, generated (stored or virtual) with expression, invisible (MySQL 8.0.23+, MariaDB), default, on-update, comment.
  - Indexes: unique, fulltext, spatial, functional (8.0.13+), prefix lengths, visibility.
  - Foreign keys, checks (MySQL 8.0.16+, MariaDB), views, routines (procedures and functions), triggers, events, users and roles.
  - Sources from `SHOW CREATE …` for views, routines, triggers and events.
  - New model kinds where none fits (events); the codec version bumped per ADR-019.
- [ ] **Fingerprints** per schema: `information_schema.tables.update_time`/`create_time` plus object counts per kind and routine `LAST_ALTERED`. Validated with the Phase 10 fingerprint harness: false positives allowed, zero false negatives; where `update_time` is unreliable (InnoDB without persistent stats) the fallback is stated and tested.
- [ ] **Describe:** `TableDescription` and `RowIdentity` (ADR-009) from primary keys, then non-null unique keys; tables with neither are read-only, as on other engines. Column origins from result metadata (S23/ADR-082).
- [ ] **Explorer and search** need no engine branch: anything missing is a capability (events, sequences on MariaDB).

## Tests

- Snapshot: the model of a fixture schema per supported version (every kind above).
- Integration: fingerprint harness on both engines; describe of tables with a PK, a unique key and neither.
- Performance: introspection of a 10k-table fixture schema within the Phase 10 budget.

## Acceptance

The explorer of a MySQL and a MariaDB server shows every kind above with sources; a change made outside SaveSlot is always detected by the fingerprint check; the 10k-table fixture loads within budget.

## Docs

`docs/user/mysql-mariadb.md`: how databases map to schemas, which objects appear.
