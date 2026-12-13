# Phase 19: v0.11 part 1: DuckDB

| | |
|---|---|
| **Status** | Draft. Revise at v0.10 feature freeze, when Phase 21's carry-over is known |
| **Milestone** | v0.11.0 (ships together with Phases 20 and 21) |
| **Depends on** | Phase 18 (v0.10 released, stability promises frozen); the engine work of Phases 10–16 |
| **Unblocks** | Phase 21 |
| **Size** | L |
| **Roadmap refs** | [§4 Engine tiers](../../roadmap.md#4-engine-support-tiers), [§6.2 Engines and capabilities](../../roadmap.md#62-multiple-engines-drivers-dialects-capabilities), [§14 Beyond v0.10](../../roadmap.md#14-beyond-v010) (item 1), [§14.1 v0.11 sketch](../../roadmap.md#141-v011-reach-sketch) |
| **Feature IDs** | Tier 2 engine support for DuckDB across the areas listed in roadmap §4 |

## Goal

DuckDB reaches **Tier 2**: connect (a file or in memory), browse, view and edit data, write SQL with completion, import, export and copy, schema tooling, explain. It works like the other engines and differs only where `Capabilities` says so. DuckDB also gives SaveSlot something no other engine does: **query a Parquet, CSV or JSON file in place**, without importing it first.

DuckDB is the cheapest engine to add after v0.10 because it is embedded, like SQLite. It uses the same shape: a synchronous engine on its own OS thread behind `SessionHandle` (ADR-018). Its nested types (`LIST`, `STRUCT`, `MAP`, `UNION`) are the first real test of the typed value layer beyond scalar values.

## In scope

- `saveslot-duckdb` engine crate (current DuckDB stable at the time of the phase, pinned exactly)
- DuckDB dialect in `saveslot-core`, `saveslot-sql`, `saveslot-lang`, the DDL generator, the type mapper and the plan parser
- Open a data file in place (Parquet, CSV, JSON) as a read-only session
- Conformance suite and language corpus for DuckDB

## Out of scope

- MotherDuck and other remote DuckDB services (network, accounts, tokens): after v0.11
- Installing or loading DuckDB extensions beyond those built into SaveSlot's DuckDB (see 19.2)
- `ATTACH` of PostgreSQL, MySQL or SQLite databases through DuckDB's scanner extensions: SaveSlot connects to those itself
- Roles, grants, activity and locks: DuckDB has none to show (roadmap §4 lists them for server engines only)
- Routine debugging

## Work breakdown

### 19.1 Decisions and spikes

- [ ] **Spike S27: the `duckdb` crate.** Measure the bundled C++ build: added binary size per platform, clean and incremental compile time, CI time on Linux, macOS and Windows (MSVC). Compare with linking a prebuilt `libduckdb`. Confirm the crate offers interrupt from another thread, streaming results (no full materialisation), Arrow output (to reuse the Parquet path in `saveslot-transfer`), and text casts for every type. Go/no-go, and whether DuckDB sits behind a default-on feature like Parquet (S18).
- [ ] **Spike S28: values and identity.** Text output and text-to-value casts for every DuckDB type, including `HUGEINT`, `UHUGEINT`, `DECIMAL(38,x)`, `INTERVAL`, `TIMESTAMP_NS`, `TIMESTAMPTZ` under the session time zone, `ENUM`, `BIT`, `BLOB`, `UUID`, `LIST`, `ARRAY`, `STRUCT`, `MAP`, `UNION`. Check that `'<text>'::<type>` round-trips every value, so writes stay lossless (roadmap §6.3, risk V4). Also check `rowid` stability across updates and checkpoints, and DuckDB's constraint checks when an `UPDATE` touches an indexed column inside a transaction (it can raise a false duplicate-key error).
- [ ] **ADR: DuckDB engine.** Threading and sharing (one `Database` per file per process, one connection per session), cancel, open modes and file locks, extension policy, values, identity, transaction conflicts, error mapping. This is the DuckDB counterpart of ADR-018.

### 19.2 Engine and sessions

- [ ] `saveslot-duckdb`: a synchronous `Engine` over one DuckDB connection, with no runtime of its own (depends on `saveslot-core` and `saveslot-model`). Each session is one OS thread serving the same `Command`s as the other engines; `saveslot-pg` dispatches on the profile's engine as it does for SQLite. Update the crate graph in `CLAUDE.md` and `scripts/check-deps.sh` in the same change.
- [ ] Sessions on the same file within one SaveSlot process share one `Database` instance. DuckDB lets only one process open a file read-write, so a file locked by another program (a notebook, a script) fails with a plain message that says which program to close or how to open the file read-only.
- [ ] Open modes: read-write (file must exist), read-only (`access_mode = 'READ_ONLY'`), create, in memory. Read-only profiles open read-only and are refused at the planner before `BEGIN`, as on every engine.
- [ ] **Extension policy.** Turn off automatic install and load of extensions and community extensions, so DuckDB never downloads code. Only extensions compiled into SaveSlot's DuckDB load (Parquet and JSON at least; the spike lists the rest). A query that needs a missing extension fails with a message that names it. This keeps the no-network-unless-asked promise (roadmap §8).
- [ ] Cancel through DuckDB's interrupt, reported as `57014` so `cancel_until_idle` works unchanged; statement timeouts as on SQLite.
- [ ] Transactions: autocommit and manual modes, read-only transactions. A write-write conflict is mapped to `40001` and retried by the existing bounded retry only if S28 confirms DuckDB has rolled the transaction back cleanly; otherwise it is reported as an error with nothing retried.
- [ ] Error mapping: DuckDB error types to SQLSTATE (`23505`, `23503`, `42P01`, `42703`, `42601`, `57014`, `25006`, …) with the DuckDB type in the detail, and positions converted to 1-based character indexes.

### 19.3 Object model and introspection

- [ ] Map DuckDB catalogs to databases and schemas to schemas: attached databases appear as databases, unlike SQLite where they are schemas.
- [ ] Introspect from `duckdb_databases()`, `duckdb_schemas()`, `duckdb_tables()`, `duckdb_columns()`, `duckdb_constraints()`, `duckdb_indexes()`, `duckdb_views()`, `duckdb_sequences()`, `duckdb_types()` (enums and named types) and `duckdb_functions()` (macros as routines).
- [ ] Row identity: the primary key; otherwise `rowid` if S28 shows it is stable enough for an optimistic edit, else the table is read-only with the reason shown.
- [ ] Fingerprints from catalog counts and DuckDB's catalog version, validated with the Phase 10 harness (false positives allowed, no false negatives).

### 19.4 Files in place

- [ ] **Open data file…**: choose a Parquet, CSV or JSON file (or a glob such as `data/*.parquet`). SaveSlot opens an in-memory, read-only DuckDB session with a view over the file. The view browses, filters, sorts and exports like a table; the console can query it with plain SQL.
- [ ] CSV and JSON use DuckDB's sniffer. The import wizard's preview (Phase 13) shows what it detected (delimiter, header, types), and the user can override it.
- [ ] Drag a data file onto the window to open it the same way.
- [ ] Recent data files appear on the connections screen; they are not saved as profiles unless the user saves them.

### 19.5 Language

- [ ] Dialect: DuckDB's PostgreSQL-like grammar plus its additions: `FROM`-first queries, `SELECT * EXCLUDE (…)`/`REPLACE (…)`, `COLUMNS(…)`, `GROUP BY ALL`, `ORDER BY ALL`, `QUALIFY`, list and struct literals (`[1, 2]`, `{'a': 1}`), lambdas (`x -> x + 1`), `PIVOT`/`UNPIVOT`, `ASOF` and `POSITIONAL` joins, `DESCRIBE`, `SUMMARIZE`, table functions in `FROM` (`read_parquet(…)`).
- [ ] Completion inside nested types: struct fields after `.`, file paths inside `read_*('…')`.
- [ ] Inspections: the engine-agnostic set.
- [ ] Corpus: statements extracted from DuckDB's sqllogictest files; thresholds as for MySQL (≥ 97% statement boundaries).

### 19.6 Tooling enablement

- [ ] Grid: nested values display as compact text and open in the JSON-style value editor; edits are validated by a server-side cast before they enter the change set.
- [ ] Type mapper pairs DuckDB ↔ PostgreSQL, CockroachDB, SQLite, MySQL/MariaDB (`saveslot-core::type_map`). Nested types map to arrays where the target has them, otherwise to JSON, flagged as lossy in the copy preview.
- [ ] Import and export through the existing pipeline; Parquet export from DuckDB uses Arrow batches directly where S27 shows that is faster.
- [ ] Dump/restore: `EXPORT DATABASE` and `IMPORT DATABASE` as the DuckDB backup format (alongside SQLite's backup API).
- [ ] DDL generator and diff (Phase 14) for tables, views, sequences, enums and macros.
- [ ] Explain: `EXPLAIN` and `EXPLAIN ANALYZE` with JSON profiling output, parsed into the normalised `Plan`.

## Acceptance criteria

1. DuckDB passes the conformance suite (in-process, so it always runs, like SQLite).
2. Language corpus threshold met; completion within the §9 budget on a 10k-table DuckDB fixture.
3. A 1 GB Parquet file opens, browses, filters and exports at constant memory without being imported.
4. Editing a DuckDB table round-trips every type S28 covers, nested types included, with no lossy write.
5. Cross-source copy PostgreSQL → DuckDB and DuckDB → SQLite pass the round-trip check.
6. With no network, every DuckDB feature in this phase works, and no extension download is attempted (checked by a test that turns off network access).

## Testing

- Conformance suite and per-engine snapshots (model, DDL, plans) on every CI platform.
- Property tests: text round-trip per type (generated values, including nested ones); UTF-8 boundaries in the lexer additions.
- A file-lock test: a second process holding the file produces the documented message, not a hang.

## Risks

- **Build cost of bundled DuckDB** (binary size, compile and CI time): S27 decides; a default-on feature keeps a slim build possible.
- **Storage format across DuckDB versions**: a file written by a newer DuckDB may not open with SaveSlot's. Detect it and say which DuckDB version wrote the file. Pin the version and update it deliberately with a changelog entry.
- **Constraint checks on updates of indexed columns** (S28): if they cannot be avoided, the apply path reports them as such instead of as a conflict, and the docs explain the workaround.
- **Nested values as text**: if a type has no lossless text form, it is read-only in the grid, as `numeric` beyond `Decimal` is handled today.

## Definition of done

Acceptance criteria green; `docs/user/duckdb.md` with the Tier 2 feature list, opening files in place, the extension policy and known differences; the ADR accepted; roadmap §4 lists DuckDB under Tier 2.
