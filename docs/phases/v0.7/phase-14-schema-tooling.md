# Phase 14: v0.7 "Schema": schema tooling

| | |
|---|---|
| **Milestone** | v0.7.0 |
| **Depends on** | Phase 10 (object model), Phase 11 (parser, formatter), Phase 12 (`DiffView`, FK navigation), Phase 13 (type mapping, pipeline) |
| **Unblocks** | Phase 15, Phase 16 (DDL for MySQL/MariaDB), Phase 17 (DDL data source) |
| **Size** | XL |
| **Roadmap refs** | [§6.4 Diff engine](../../roadmap.md#64-database-object-model-and-introspection), [§7.9 SC](../../roadmap.md#79-schema-tooling-sc), [§7.12 DBG](../../roadmap.md#712-routine-development-and-debugging-dbg) |
| **Feature IDs** | SC-1–SC-10; DBG-2, DBG-3; IO-9; WS-6 |

## Goal

Users change schemas through forms that show exactly the SQL they will run, generate DDL for anything, see their schema as an ER diagram, and compare two schemas (or a schema and a folder of DDL) to get a reviewed migration script. Routines and triggers get a real edit-compile-run loop. All of it rests on one **object model complete enough to recreate a schema**, one **diff engine**, one **DDL generator per dialect** and one **runner** for schema changes.

## In scope

- Structured model fields and introspection for every kind the generators cover
- The diff engine and a DDL generator per dialect, proven by a live property test
- One runner for schema changes, with the product's safety rules
- Drop with dependency preview; create and modify dialogs for all major object kinds
- Routine and trigger editing with compile diagnostics
- SQL generator (DDL for selections, with data)
- Text diff in the shared `DiffView`
- Reading DDL files into a model; schema compare and migration scripts
- Virtual foreign keys and virtual columns
- ER diagrams with export (`saveslot-diagram`)

## Out of scope

- DDL data sources from files (SC-11, Phase 17); the builder that reads DDL files is done here, for compare
- PL/pgSQL language support (Phase 15)
- The full role dialog and the grants editor, including default privileges (Phase 15); a role stub ships here
- MySQL and MariaDB DDL (Phase 16)

## Work breakdown

### 14.1 Decisions and spikes

- [ ] **ADR-058: diff semantics.**
  - Identity across sides: by kind, schema and name, never by OID; routines also by argument types.
  - Constraints and indexes by name, or by definition where names are generated or missing.
  - Renames are an opt-in suggestion, never automatic.
  - Normalisation of types, defaults and expressions through the parser, not as text.
  - Which fields each kind compares; column order ignored unless asked.
  - The model level each comparison needs; whether a compare may span engines.
- [ ] **ADR-059: schema crate and statements.**
  - Where diff, generators and the DDL-to-model builder live. `saveslot-model` cannot use the formatter in `saveslot-lang`, which depends on it; the proposal is a new pure crate `saveslot-schema`.
  - Generators return statements that say where they run (inside the transaction, before or after it, or on their own) and whether they are destructive.
  - The fate of `describe::format_pg_ddl` and `table_copy::copy_ddl`.
  - New `Capabilities` flags.
- [ ] **Spike S26: DDL on CockroachDB.** Supported `ALTER`s, DDL in explicit transactions and failures reported after `COMMIT`, schema-change duration, routine error positions, partitioning and hash-sharded indexes. Also PostgreSQL statements that cannot run in a transaction.
- [ ] **Spike S19: diagram canvas.** 200 table boxes and 400 orthogonal edges at 60 fps: hit testing, culling, names only at small zoom.
- [ ] **Spike S20: layout and image export.** Layered layout (crates vs our own) under 2 s for 200 tables, off the UI thread; SVG and PNG without GPUI.

### 14.2 Running schema changes (SC-3, SC-4)

- [ ] **Runner.**
  - It runs exactly the previewed statements in one transaction, with any statements placed before or after it around it. If the engine lacks transactional DDL, or a statement must run on its own, it warns and runs them one by one, stopping at the first error.
  - Read-only profiles refuse before `BEGIN`; production profiles confirm; guard rails apply; history records the statements; the affected schemas are refreshed afterwards.
  - A failure at or after `COMMIT` is an ambiguous commit: never retried, the schema is refreshed, and the user is told.
- [ ] **Drop with dependency preview.** The dependents (recursively) and what `CASCADE` would remove are listed before running; the user chooses `RESTRICT` or `CASCADE` where the engine has it.

### 14.3 Object model for diff and DDL

- [ ] An object key independent of OIDs.
- [ ] Structured fields, filled by introspection on all three engines, for every kind the generators cover:
  - Identity and generated columns, check and foreign-key details, index key elements.
  - Sequences, types, domains, extensions, partitions and storage options.
  - Routines, triggers, rules, policies, owners and grants.
  - Engine-specific details: CockroachDB hash-sharded indexes and column families; SQLite `STRICT`, `WITHOUT ROWID`, `AUTOINCREMENT`.
- [ ] A `MODEL_VERSION` bump, so cached models are read again.
- [ ] A random schema generator per dialect for the property tests.

### 14.4 Diff engine

- [ ] `diff(left, right, opts) -> Vec<Change>`; `Change { kind: Create | Drop | Alter(Vec<AlterOp>), object, destructive, depends_on }`.
- [ ] Ordering: topological over dependency edges; dependents dropped first; views dropped and recreated around column type changes they depend on; foreign keys added after both tables exist.
- [ ] Destructive changes flagged with an explanation: dropping a table or column, type narrowing, `NOT NULL` on an existing column, unique or check constraints on existing data.

### 14.5 DDL generators

- [ ] A generator per dialect: `create`, `drop` (with `CASCADE`), `alter(change)`, `comment`, `grant`. Options: `IF [NOT] EXISTS`, owners, grants, comments, schema qualification, quoting. Output goes through the Phase 11 formatter.
- [ ] Coverage, PostgreSQL and CockroachDB:
  - Tables: columns, defaults, identity and generated columns, constraints, partitioning, storage parameters, row-level security.
  - Views and materialized views.
  - Indexes: method, partial, `INCLUDE`, expressions, `CONCURRENTLY`.
  - Sequences, schemas, types (enum add value, composite, range), domains.
  - Functions and procedures, triggers, rules, policies.
  - Extensions, comments, grants.
- [ ] Coverage, SQLite: tables, views, indexes and triggers. The 12-step table rebuild handles the `ALTER`s SQLite lacks; it is generated and shown explicitly, runs in one transaction, and switches foreign-key enforcement off before it and back on after it.
- [ ] **Live property test:** for random schema pairs (a, b), apply `diff(a, b)` to a database at `a`, introspect, and check that the result equals `b` (after normalisation). Nightly on PostgreSQL and CockroachDB, per PR on a small seed set; SQLite for its subset.

### 14.6 Create and modify dialogs (SC-1, SC-2, SC-4)

- [ ] **Pattern.** A dialog edits a copy of the model object. `diff(original, edited)` drives a live DDL preview, and **Execute** runs the previewed statements through the runner, then refreshes the model. A table changed on the server since the dialog opened is detected before running.
- [ ] **Table dialog tabs:** Columns, Keys, Foreign keys, Checks, Indexes, Partitioning, Options, Comment.
- [ ] **Other dialogs:**
  - View and materialized view, index (`CONCURRENTLY` runs outside the transaction), sequence, schema.
  - Enum, composite and domain types; extension.
  - Function and procedure (opens the routine editor, §14.7); trigger.
  - Role, as a stub for Phase 15, with no passwords.
- [ ] Every dialog offers **Copy SQL** and **Open in console** instead of running.

### 14.7 Routine and trigger editing (DBG-2, DBG-3)

- [ ] **Routine editor tab:** signature header and body editor. **Compile** runs `CREATE OR REPLACE` through the runner, and server errors map to a line and column in the body.
- [ ] **Run** with a parameter prompt typed from the signature; procedures show their `INOUT`/`OUT` values.
- [ ] An unsaved and uncompiled indicator, and a local history of compiled versions (in `saveslot.db` until Phase 17).
- [ ] Triggers and rules use the same flow, with the trigger function opened alongside.

### 14.8 SQL generator (SC-5, IO-9)

- [ ] Select any objects to get their DDL in dependency order, with options (drops first, `IF NOT EXISTS`, owners, grants, comments, data as `INSERT`/`COPY`). The script regenerates live, and can be copied, saved or opened in a console.
- [ ] Data streams through the Phase 13 pipeline into the same script file.

### 14.9 DiffView text mode (WS-6)

- [ ] Phase 12's `DiffView` gets a text mode: side-by-side and unified, word-level and syntax highlighting, navigation. It is used by compare here, and later by local history (Phase 17) and plan comparison (Phase 15).

### 14.10 DDL files to model

- [ ] A folder of `.sql` files is read into a model per dialect, with the diff engine's normalisation. Unsupported statements are reported with file and line.
- [ ] Used by schema compare here, and by the DDL data source in Phase 17 (SC-11).

### 14.11 Schema compare and migration (SC-7, SC-8)

- [ ] **Compare dialog:** each side is a data source schema, a snapshot, or a folder of DDL files.
- [ ] **Result view:** a tree by status, per-object DDL side by side in `DiffView`, and filters by kind and for destructive changes.
- [ ] **Migration script:**
  - A checkbox per change; dependencies are checked automatically; destructive changes start unchecked and are marked.
  - A direction toggle.
  - The script opens in a console and is never run automatically. It can be saved as a file with a header naming source, target and time, without credentials.
- [ ] **Snapshots:** a schema's model saved in `saveslot.db`, to compare against later.

### 14.12 Virtual foreign keys and columns (SC-6)

- [ ] **Virtual foreign keys** are declared in the explorer, or from a frequent join. They are stored per data source in a user-level `virtual.toml`, which moves into the workspace in Phase 17.
- [ ] **Virtual columns** are a single parsed expression added to the grid query as a read-only column.
- [ ] **Consumers:** FK navigation (`fk_nav::fk_links`, ADR-040), join completion, the dependencies view and diagrams. Virtual items look different everywhere.

### 14.13 ER diagrams (SC-9, SC-10)

- [ ] **`saveslot-diagram`** (no GPUI):
  - A scene from the model: detail levels, related tables to depth N, crow's-foot cardinality, virtual edges.
  - Layered layout with orthogonal routing, off the UI thread.
  - Export to SVG, PNG, Mermaid `erDiagram`, PlantUML and DBML.
- [ ] **Diagram view:**
  - Open from a selection or a schema; table boxes with key markers; edges highlighted on hover.
  - Pan and zoom, a mini-map, re-layout, adding and removing tables.
  - Dragged positions are saved per diagram.

## Acceptance criteria

1. The live diff property test passes nightly on PostgreSQL and CockroachDB for 1,000 random schema pairs, and on SQLite for its supported subset.
2. Adding a column, a foreign key and a partial index through the table dialog shows the exact SQL that then runs, and the model refreshes.
3. Dropping a table with three dependent views lists all three before running.
4. Comparing a database to a folder of DDL files generates a migration that, applied to the database, makes a second compare report zero differences.
5. The ER diagram of the 200-table subset of the large fixture lays out in < 2 s, and its Mermaid export renders in a Mermaid viewer.
6. The ER diagram of the 200-table subset pans and zooms at 60 fps, measured in a real window.
7. Compiling a function with a body error underlines the right line in the routine editor.
8. A virtual FK makes FK navigation and join completion work on a schema without real FKs.

## Testing

- **Snapshot:** DDL output for every object kind and option combination, per dialect; introspected models of the fixture schema on each engine.
- **Property:**
  - Diff and apply on live databases (§14.5).
  - `diff(a, a)` is empty for every generated schema.
  - Parsing the generator's script gives back the same model, offline (§14.10).
- **Unit:** dependency ordering on crafted graphs (cycles through foreign keys resolved by adding constraints last); error positions in routine bodies.
- **UI:** in every dialog the previewed text equals the executed text (fake session); read-only profiles refuse and production profiles confirm before anything runs.
- **Layout:** deterministic layout snapshots (positions rounded) for small graphs.

## Subphases

This phase is too large for one change. It is implemented as the subphases below; each has its own checklist, tests and acceptance. The criteria above are met when all of them are done. Tables come first, end to end on all three engines, so the first dialogs ship before the long tail of object kinds.

| Subphase | Scope | Depends on | Size |
|---|---|---|---|
| [14a](phase-14a-spikes-and-adrs.md) | ADR-058 (diff semantics), ADR-059 (schema crate, statements); spikes S26 (CockroachDB DDL), S19 (canvas), S20 (layout, image export) | Phases 10, 11, 13 | M |
| [14b](phase-14b-runner-and-drop-preview.md) | Schema change runner; drop with dependency preview (SC-3, SC-4) | 14a | M |
| [14c](phase-14c-object-model.md) | Object model for diff and DDL: core kinds, identity, generator of random schemas | 14a | L |
| [14d](phase-14d-diff-engine.md) | Diff engine: changes, ordering, destructive classification | 14a, 14c | L |
| [14e](phase-14e-ddl-postgres.md) | DDL for PostgreSQL and CockroachDB, core kinds; live property test | 14b, 14c, 14d | L |
| [14f](phase-14f-ddl-sqlite.md) | DDL for SQLite, table rebuild | 14e | M |
| [14g](phase-14g-table-dialog.md) | Table dialog and the dialog pattern (SC-1) | 14b, 14e, 14f | L |
| [14h](phase-14h-types-domains-partitions.md) | Types, domains, extensions, partitions, materialized views: model, diff, DDL | 14e | L |
| [14i](phase-14i-routines-triggers-grants.md) | Routines, triggers, rules, policies, grants: model, diff, DDL; full property test | 14e, 14f, 14h | L |
| [14j](phase-14j-routine-editor.md) | Routine and trigger editor (DBG-2, DBG-3) | 14b, Phase 11 | L |
| [14k](phase-14k-object-dialogs.md) | Other object dialogs; table Partitioning and Options tabs (SC-2) | 14g, 14h, 14i, 14j | L |
| [14l](phase-14l-sql-generator.md) | SQL generator, DDL with data (SC-5, IO-9) | 14h, 14i, Phase 13 | M |
| [14m](phase-14m-diffview-text.md) | `DiffView` text mode (WS-6) | Phases 11, 12 | M |
| [14n](phase-14n-ddl-to-model.md) | DDL files to model | 14h, 14i, Phase 11 | L |
| [14o](phase-14o-schema-compare.md) | Schema compare, snapshots, migration script (SC-7, SC-8) | 14m, 14n | L |
| [14p](phase-14p-virtual-keys.md) | Virtual foreign keys and columns (SC-6) | Phases 11, 12 | M |
| [14q](phase-14q-diagram-engine.md) | `saveslot-diagram`: scene, layout, export (SC-9, SC-10) | 14a | L |
| [14r](phase-14r-diagram-view.md) | Diagram view (SC-9) | 14a, 14p, 14q | L |

Suggested order:

- **Schema track:** 14a → 14b and 14c → 14d → 14e → 14f → 14g. Then 14h → 14i, followed by 14k, 14l and 14n, and finally 14o.
- **Alongside:**
  - 14j once 14b is done.
  - 14m and 14p at any time.
  - 14q once 14a is done, then 14r after 14p.

14b is the first change users see. Each user-visible subphase adds its own section to `docs/user/schema-tools.md` (routines: `docs/user/routines.md`).

## Risks

- **Diff correctness** is safety-critical (roadmap V5): never auto-run, destructive changes opt-in, property tests against real databases, and every run goes through one runner with the safety rules.
- **False differences:** a server and a DDL file spell the same thing differently (`int` vs `integer`, extra parentheses in checks). Normalisation through the parser (ADR-058) and the offline round trip (§14.10) catch this before compare ships.
- **CockroachDB DDL:** limited `ALTER` support, schema changes that finish after `COMMIT`, and slow schema changes. S26 decides what the runner and the property test do about them.
- **Cached models** are read again after the `MODEL_VERSION` bump; large catalogs take one slow start.
- **SQLite ALTER limitations:** rebuild scripts are generated explicitly and labelled; users see every step.
- **Diagram performance:** S19 decides scope; the fallback is names-only rendering beyond a node count.

## Definition of done

Acceptance criteria green; `docs/user/schema-tools.md` (running changes, dropping, dialogs, generator, compare, virtual FKs, diagrams) and `docs/user/routines.md` written.
