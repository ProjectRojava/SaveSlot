# Phase 10: v0.3 "Model": object model, explorer, SQLite

| | |
|---|---|
| **Milestone** | v0.3.0 |
| **Depends on** | Phase 9 (local store, task system, shell) |
| **Unblocks** | Phase 11, Phase 12 |
| **Size** | XL |
| **Roadmap refs** | [§6.2 Engines and capabilities](../../roadmap-v1.md#62-multiple-engines-drivers-dialects-capabilities), [§6.4 Object model](../../roadmap-v1.md#64-database-object-model-and-introspection), [§7.3 EX](../../roadmap-v1.md#73-database-explorer-and-object-model-ex), [§7.4 NAV](../../roadmap-v1.md#74-navigation-and-search-nav) |
| **Feature IDs** | EX-1–EX-12; CN-13, CN-14; NAV-1 (objects, actions), NAV-5, NAV-7; TX-7 |

## Goal

Replace the per-session lazy schema cache with a **complete, persisted, typed object model** that every later feature reads from: the explorer, completion, schema compare, diagrams, find usages. Prove the multi-engine abstractions by adding **SQLite** as the second driver before anything else grows PostgreSQL-shaped assumptions.

## In scope

- `Capabilities` and the engine-generic `Driver`/`Dialect` split; driver conformance suite
- `saveslot-sqlite` driver
- `saveslot-model` crate: object graph, ids, dependencies, serialization
- Introspection levels, visibility patterns, background introspection, fingerprint refresh
- Explorer for all object kinds, source/DDL views, quick documentation, dependencies, statistics, comments, favorites
- Multiple databases per PostgreSQL data source in one tree
- CockroachDB-specific explorer nodes
- Search Everywhere / Go to Object / Find Action; search in object sources; back/forward navigation
- Read-only enforcement for every engine

## Out of scope

- Diff engine and DDL generation for every object kind (Phase 14)
- Parsing object sources to derive dependencies (Phase 11 adds parser-derived edges)
- Files and symbols in Search Everywhere (Phase 17)

## Work breakdown

### 10.1 Decisions and spikes

- [ ] **ADR: capability model.** The `Capabilities` bitflags and the rule "UI branches on capabilities, never on `EngineKind`". Add a CI grep that fails on `EngineKind::` matches in `saveslot-app` outside an allow-listed module (connection form icons).
- [ ] **Spike S12: model storage (roadmap Q2).** Build the model for the 10k-table fixture (§10.9) and compare (a) postcard blobs per schema in `saveslot.db` and (b) normalized tables. Measure load-to-explorer time, incremental update cost for one schema, and FTS over sources. Record the choice.
- [ ] **Spike S13: fingerprints.** Validate the per-schema fingerprint queries (PG: count + max `age(xmin)` across `pg_class`, `pg_proc`, `pg_type`, `pg_constraint`, `pg_attribute` by namespace; CRDB: descriptor versions from `crdb_internal`). Run 1,000 random DDL operations and check that every one changes the fingerprint of the right schema. False negatives must be zero; false positives are acceptable.
- [ ] **ADR: SQLite threading.** `rusqlite` connections on a dedicated blocking pool (one OS thread per session) behind the same actor interface; cancel via `sqlite3_interrupt` (`InterruptHandle`).

### 10.2 Engine abstraction (`saveslot-core`)

- [ ] `EngineKind { Postgres, Cockroach, Sqlite, MySql, MariaDb }`; `ServerInfo` gains `engine`, `version: semver-ish`, `capabilities`.
- [ ] Split `Dialect` into a trait with per-engine impls: `quote_ident`, `fold_case`, `type_catalog()`, `estimate_rows`, `page_query`, `ddl_for(object)` (read-only reconstruction for now), `read_only_session_sql()`, `explain_sql(kind)` (stub).
- [ ] Audit every `ServerFlavor` branch from v0.1 and move it behind `Dialect` or `Capabilities`.
- [ ] `ConnectionProfile` gains `engine` and engine-specific settings (`SqliteSettings { path, open_mode: ReadWrite | ReadOnly | Create, journal_mode, foreign_keys: bool }`).

### 10.3 Driver conformance suite (`crates/saveslot-conformance`)

- [ ] A test crate with engine-generic tests parameterized by a `TestTarget` (URL/path + fixtures): connect, server info, introspection of the fixture schema (expected model as a snapshot per engine), paging + sort + filter, run_script with multiple results, errors with positions, cancel, apply edit plans (update/insert/delete, conflict), streaming export, read-only enforcement.
- [ ] Every engine runs the suite in CI. An engine-specific skip needs a written reason in the test.

### 10.4 SQLite driver (`saveslot-sqlite`)

- [ ] Open modes, `PRAGMA foreign_keys`, `busy_timeout`; attached databases shown as schemas (`main`, `temp`, attached names).
- [ ] Values as text (`sqlite3_column_text`) with declared type and storage class kept in `ColumnMeta` (SQLite is dynamically typed; the grid shows the storage class when it differs from the declared affinity).
- [ ] Introspection from `sqlite_schema` and `pragma_table_xinfo`, `pragma_index_list`, `pragma_index_xinfo`, `pragma_foreign_key_list`. DDL = stored `sql` text.
- [ ] Row identity: PK, or `rowid` for rowid tables (not `WITHOUT ROWID`), mirroring CRDB's hidden `rowid`.
- [ ] Editing through the existing planner with SQLite casts (`CAST(? AS <affinity>)` only where the declared type has a clear affinity; otherwise bind as text).
- [ ] File picker and "New database file" in the connection form; recent files list.

### 10.5 Object model (`saveslot-model`)

- [ ] Types per roadmap §6.4: `DataSourceModel`, `Database`, `Schema`, and one struct per object kind with common `ObjectMeta { id: ObjectId, name, kind, owner, comment, introspected_at, level }`.
- [ ] `ObjectId`: engine OID where available (`Oid(u32)`), otherwise `Path(Vec<Name>)`. Lookups by id and by qualified name, with case folding from the dialect.
- [ ] Dependency edges: `Vec<Dependency { from, to, kind: Normal | Auto | Internal | Extension }>` with reverse index.
- [ ] Serialization (format chosen in S12) with a `model_version`; mismatched versions are discarded and re-introspected.
- [ ] Engine coverage:
  - PostgreSQL: every kind listed in roadmap §6.4, including partitions (with bounds), policies (RLS), publications/subscriptions, FDWs/servers/user mappings (no secrets), event triggers, operators, aggregates, collations.
  - CockroachDB: PG-compatible subset + regions, zone configs, changefeed and other jobs, hash-sharded/inverted/partial index details, `rowid`.
  - SQLite: tables, views, indexes, triggers, virtual tables (shown, read-only).

### 10.6 Introspection pipeline

- [ ] Introspection queries per level (Names / Structure / Sources), per schema, one schema per task step, as a background task with progress "schema 12/40".
- [ ] Visibility patterns (CN-13): include/exclude glob lists per data source for databases and schemas; excluded schemas are never introspected.
- [ ] Level selection (CN-14): automatic default by object count (roadmap §6.4 table) with per-schema override in the explorer context menu.
- [ ] Refresh triggers: manual (F5 on any node refreshes its schema), after DDL in any SaveSlot session (invalidate the schema named in the statement; whole database if unknown until Phase 11's parser), fingerprint check on reconnect and optional interval.
- [ ] PG dependencies from `pg_depend` + `pg_rewrite` (views → tables/columns). CRDB from `crdb_internal.forward_dependencies`/`backward_dependencies` where available.
- [ ] Statistics (EX-7) loaded on demand, not cached across restarts: `pg_total_relation_size`, `pg_indexes_size`, `pg_stat_user_tables`; CRDB `SHOW RANGES` summary; SQLite `dbstat` if compiled in.

### 10.7 Explorer UI

- [ ] Tree from the model: data source → database → schema → kind groups with counts → objects → children (columns, indexes, keys, triggers, partitions).
- [ ] Icons per kind; badges: PK/FK/unique on columns, "partitioned", "RLS on", "unlogged", "virtual".
- [ ] Filter box (name substring + `kind:` prefix filter), "Show system objects", "Hide empty groups", sort by name/kind.
- [ ] Object source view (EX-3): read-only `Editor` tab with the DDL/source; "Copy DDL"; for routines, the full `CREATE OR REPLACE` text.
- [ ] Quick documentation (EX-4): `Ctrl+Q` popover on explorer nodes (later also in the editor): signature/columns, comment, keys, row estimate, size, last introspected.
- [ ] Dependencies view (EX-6): "Depends on" / "Used by" tree in a tool window, with a graph toggle (simple layered layout; full diagram engine arrives in Phase 14).
- [ ] Statistics panel (EX-7) in the table tab as a new "Info" sub-tab.
- [ ] Comments (EX-8): edit dialog → previewed `COMMENT ON …` → run → model refresh.
- [ ] Favorites (EX-9): star objects; a Favorites group at the top of each data source; persisted per profile.
- [ ] Context actions (EX-10): copy qualified name, copy DDL, open data, open in new console with `SELECT * FROM … LIMIT 100`, refresh.
- [ ] Multiple databases (EX-11): opt-in per PG data source "Show all databases"; each opened database gets its own metadata session.
- [ ] CRDB nodes (EX-12): Regions, Jobs (with status, progress, pause/resume/cancel with confirmation), Changefeeds; ranges per table in the Info tab.

### 10.8 Navigation and search

- [ ] Search index in memory, built from all loaded models: object names, qualified names, kinds, comments. Fuzzy matching (camel humps and underscore segments: `ord_it` → `order_items`) and ranking (exact > prefix > fuzzy; favorites and recent boosted).
- [ ] Go to Object (`Ctrl+N`), Find Action (`Ctrl+Shift+A`, lists every action with its binding), Search Everywhere (`Shift Shift`, tabs: All / Objects / Actions / Settings).
- [ ] Search in sources (NAV-5): FTS over view/routine/trigger bodies stored in the model; results open the source view at the match.
- [ ] Back/forward (NAV-7): navigation history across tabs and explorer selections, `Ctrl+Alt+Left/Right` (macOS `Cmd+[`/`Cmd+]`).

### 10.9 Read-only for every engine (TX-7)

- [ ] `Dialect::read_only_session_sql()` and SQLite `SQLITE_OPEN_READONLY`. If the engine cannot enforce read-only at the session level, the connection fails, as in v0.1.
- [ ] Until Phase 11's parser classifies statements, the second layer is the v0.1 splitter's `kind_hint`; Phase 11 replaces it.

### 10.10 Fixtures

- [ ] `dev/fixtures/large/` generator script: 10k tables across 40 schemas, 200k columns, 5k views, 2k functions, FKs between schemas. Used by S12, benchmarks, and acceptance tests.
- [ ] Per-engine "every object kind" fixtures (PG, CRDB, SQLite) with expected model snapshots.

## Acceptance criteria

1. The 10k-table PG fixture introspects at Level 2 in < 30 s on the CI runner, in the background, with the explorer usable during introspection; after restart the explorer is fully browsable in < 1 s, offline.
2. SQLite passes the full conformance suite; the CI grep finds no `EngineKind` branching in the app.
3. Every object kind in the PG and CRDB fixtures appears in the explorer with correct source text (snapshot tests).
4. Running `ALTER TABLE … ADD COLUMN` in a console updates that table in the explorer within 1 s; an external change (another client) is picked up by the fingerprint check on reconnect.
5. Go to Object finds any of the 10k tables in < 50 ms per keystroke.
6. Dependencies view for a view lists its base tables and columns; for a table lists its views, FKs from other tables, and triggers.
7. A read-only SQLite profile rejects `INSERT` at the driver level.

## Testing

- Conformance suite per engine (PG all supported majors, CRDB two majors, SQLite bundled).
- Model snapshots (`insta`) per engine fixture; serialization round-trip property tests.
- Fingerprint property test (S13 harness kept as an integration test, 200 random DDL ops per run).
- Search ranking unit tests with a fixed corpus.
- UI: explorer filtering and favorites, quick-doc content, navigation history.

## Risks

- **Model scope creep:** dozens of PG object kinds. Each kind needs only names + source at Level 3 to ship; structured fields are added when a later phase needs them.
- **Large catalogs on slow links:** per-schema steps keep the UI responsive; Level 1 default for very large schemas.
- **SQLite's dynamic typing** stresses the "text plus type" model: storage-class display covers it; editing binds text, which SQLite accepts for any column.

## Definition of done

Acceptance criteria green; conformance suite in CI for three engines; ADRs for capabilities, model storage, and SQLite threading merged; `docs/user/explorer.md` and `docs/user/sqlite.md` written.
