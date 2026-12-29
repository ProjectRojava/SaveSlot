# ADR-019: Object model, per-schema storage and schema fingerprints

- **Status:** Accepted. Part of Phase 10 (10.5, 10.6, 10.10; spikes S12 and S13). Builds on ADR-017.
  The explorer and search that read the model (10.7, 10.8) are not part of this slice.

## Context
v0.1 cached a flat list of relations per session. Later features (explorer, completion, schema compare,
diagrams, find usages) need every object kind with its structure and dependencies, available offline, and
cheap to keep fresh on a database with tens of thousands of objects.

## Decision

### The model (`saveslot-model`)
- A pure crate (core, serde, postcard, thiserror; no I/O, no UI) holds the data types, the lookup index, the
  codec, level selection and refresh decisions. The drivers fill it (`saveslot-pg::SessionHandle`,
  `saveslot-sqlite::Engine`), the store keeps it, the UI will read it.
- `DataSourceModel → DatabaseModel → SchemaModel → Object { meta, body }`. Kinds: tables, partitioned, views,
  materialized views, foreign and virtual tables, sequences, functions, procedures, aggregates, types, domains,
  collations, operators, triggers, rules, policies, extensions; and database-level objects (foreign data
  wrappers and servers, publications, subscriptions, event triggers, CockroachDB regions and changefeeds).
- **`ObjectId::Oid { class, oid }`, not the spec's `Oid(u32)`.** PostgreSQL numbers objects per catalog, so a
  `pg_class` row and a `pg_proc` row can share an oid; the catalog is part of the identity. Engines without
  oids (SQLite) use `Path(["schema", "name"])`.
- Edges are stored per schema (the `from` is in that schema) so replacing a schema replaces its edges. Foreign
  key and trigger edges are not stored: `ModelIndex` derives them from the bodies, by name, across schemas.
- **A view's `definition` is the full `CREATE` statement on every engine.**
- Members of an extension and helpers the server creates (range constructors, `Internal` dependency) stay in the
  model; `ModelIndex::is_member` is what the explorer uses to hide them by default. Dropping them at
  introspection would break "used by" answers and cost a catalog join per query.
- Grants, view text and routine bodies exist only at level `Sources`. Comments are read from `Structure` up (one cheap query per schema): the explorer shows them in quick documentation and the comment editor starts from them.

### Levels and the pipeline
- `Names` (kinds and names), `Structure` (columns, keys, indexes, partitions, comments, routine signatures, dependencies),
  `Sources` (bodies, grants). CN-14: a schema of more than 2,000 objects is read at `Names`, a pinned
  or opened schema at `Sources`, an explicit per-schema level beats both (`choose_level`).
- An unknown schema is first read at `Names` to count it; only then is the deeper pass chosen.
- `SessionHandle::introspect_database` steps through the visible schemas one at a time, reports
  `Progress { schema, index, total }`, honours a cancel flag between schemas (a cancelled run returns
  `Cancelled` and nothing, so a half-refreshed model is never stored), keeps schemas whose fingerprint and level
  still suffice, and reports the schemas that vanished. Schemas excluded by the visibility patterns are never
  queried. System schemas are skipped unless asked for.
- A schema read retries once on `XX000`/`42P01`: DDL running elsewhere can drop an object between the schema's
  queries (CockroachDB: "could not open relation").
- Catalog queries are filtered by the schema's namespace oid, one query per catalog family (about ten per
  schema at `Structure`), values as text. CockroachDB has dedicated queries where `pg_catalog` is incomplete or
  slow (columns with `attishidden`, no rules, regclass-based dependencies, regions and changefeed jobs).
  CockroachDB jobs are listed on demand by the explorer, not cached.
- Statistics (sizes) are read on demand (`relation_stats`) and never stored: `pg_total_relation_size` and
  friends; the ranges of the table on CockroachDB (`SHOW RANGES … WITH DETAILS`); `dbstat` on SQLite.
- Visibility patterns (`ConnectionProfile.visibility`, `connections.toml`) are glob lists, `*` and `?`,
  case-insensitive, exclude wins, an empty include admits everything.

### S12: storage — postcard blobs, one per schema
Measured on the roadmap's large model (`saveslot_model::synthetic`, 40 schemas, 10,000 tables, 220,000 columns,
5,000 views, 2,000 functions; release build, in-memory SQLite; test
`crates/saveslot-store/tests/spike_s12_model_storage.rs`, run with `--ignored`):

| | blob per schema | normalized (objects + columns only) |
|---|---|---|
| save everything | 21 ms | 164 ms |
| load everything | 59 ms | 102 ms |
| replace one schema | 3.6 ms | 6.4 ms |
| size | 10.3 MB | 9.1 MB |

The normalized layout is a lower bound (constraints, indexes, bodies and grants would add tables and joins) and
is still slower to load and save, so blobs win. Costs accepted: no SQL over the model (search is an in-memory
index built from the loaded model, 24 ms for 17,000 names as a trigram FTS table if it is ever wanted on disk),
and a model-version bump discards the cache.
- `saveslot.db` gets `model_schema (profile, database, schema, model_version, level, fingerprint,
  introspected_at, blob)` and `model_shared`. A blob is `[u32 LE model version][postcard]`; another version or
  an undecodable blob is deleted and that schema is introspected again. There are no migrations of stored
  models. The cache holds names, types and definitions, never row data.
- Offline: the explorer can load the cache without a server (59 ms for the large model).

### S13: fingerprints
A schema's fingerprint is a cheap value that changes whenever its model would.
- **PostgreSQL:** md5 over `(count, max xmin, sum xmin)` of the catalogs that describe a schema (`pg_class`,
  `pg_attribute`, `pg_attrdef`, `pg_constraint`, `pg_index`, `pg_proc`, `pg_type`, `pg_enum`, `pg_trigger`,
  `pg_rewrite`, `pg_policy`, `pg_collation`, `pg_operator`, `pg_extension`, `pg_description`). Any DDL inserts,
  updates or deletes a row of one of them. `xmin` is compared for equality only, so wraparound does not matter.
  Grants live in `pg_class.relacl` and are covered by `pg_class`.
- **CockroachDB:** `crdb_internal` is restricted, so the fingerprint is an md5 of a content hash of the
  definitions (columns, constraints, indexes, views, routines, types, comments, privileges). It reads more than
  PostgreSQL's but is still one query per schema.
- **SQLite:** `PRAGMA schema.schema_version`.
- `RefreshAction::Keep` needs equal fingerprints *and* a stored level at least the wanted one; a missing
  fingerprint always refreshes.
- **Harness** (`crates/saveslot-conformance/tests/fingerprint.rs`, kept as a test): seeded random DDL (tables,
  columns, indexes, views, defaults, constraints, comments, grants) on an isolated schema; after each statement
  the model at `Sources` is compared with the previous one. The contract is *zero false negatives* (the model
  changed, the fingerprint did not); false positives only cost a re-read. Result of the first full runs (seed
  `0x5eed5105`): SQLite 91 operations applied, 0 false negatives, 0 false positives; PostgreSQL 148, 0 false
  negatives, 1 false positive; CockroachDB 146 (200 requested), 0 false negatives, 0 false positives. The default
  run is 200 operations (60 on CockroachDB, where every statement and read takes about a second; the full run
  needs five minutes). `SAVESLOT_FP_OPS` and `SAVESLOT_FP_SEED` override.

### Measured on the 10k-table PostgreSQL fixture (`dev/fixtures/large/generate.sh`, local Docker)
17,000 objects: `Names` 5.2 s, default (`Structure`) 11.3 s, `Sources` 12.3 s; checking 40 unchanged schemas by
fingerprint 3.0 s. The phase target (Level 2 in under 30 s, in the background) holds with margin. CockroachDB was
not measured at this size.
Re-measured with the explorer in place (debug build): `Names` 2.9 s, default 8.8 s, `Sources` 10.7 s,
fingerprint check 2.8 s.

### S13 at length
A run of 1,000 random DDL operations on PostgreSQL applied 842 of them (the rest were invalid on the current
state): no false negatives, one false positive. SQLite applied 569 with no false positive. CockroachDB, where
each statement takes seconds, ran 150 (104 applied): none missed. The default per-run length stays at 200
(60 on CockroachDB) as the regression check.

## Consequences
- Adding an object kind or field changes `MODEL_VERSION`; stored models are dropped, never migrated. One
  exception: version 6 is still read (ADR-098).
- SQLite has no dependency catalog: view dependencies are not derived yet (a parser-based pass is Phase 11). A
  SQLite view whose table was dropped is listed without columns instead of failing the schema.
- The pipeline is an API on `SessionHandle`; running it on connect, as a background task with the status bar's
  "schema 12/40", belongs to the explorer (10.7), as does deciding when to refresh after DDL.
- CockroachDB fingerprints are heavier and PostgreSQL's depends on `xmin` semantics; both are covered by the S13
  harness, which should be re-run when a new server version is added to the test matrix.

## Amendment (Phase 14): CockroachDB view texts are read by name

`pg_get_viewdef(oid)` on CockroachDB can return the text of a same-named view in another schema (seen with two
schemas each holding a view `names`). Level-3 sources, the fingerprint and the table description therefore read
`pg_views` and `pg_matviews`, matched by schema and name. This departs from the rule of filtering CockroachDB
catalog queries by oid, which is there for speed: the relations are still chosen by namespace oid, and on 200
views the joined query took about 40 ms where `pg_get_viewdef` per row took about 1.8 s.
