# Phase 14: v0.7 "Schema": schema tooling

| | |
|---|---|
| **Milestone** | v0.7.0 |
| **Depends on** | Phase 10 (object model), Phase 11 (parser, formatter), Phase 13 (type mapping) |
| **Unblocks** | Phase 15 |
| **Size** | XL |
| **Roadmap refs** | [§6.4 Diff engine](../../roadmap.md#64-database-object-model-and-introspection), [§7.9 SC](../../roadmap.md#79-schema-tooling-sc), [§7.12 DBG](../../roadmap.md#712-routine-development-and-debugging-dbg) |
| **Feature IDs** | SC-1–SC-10; DBG-2, DBG-3; IO-9; WS-6 |

## Goal

Users change schemas through forms that show exactly the SQL they will run, generate DDL for anything, see their schema as an ER diagram, and compare two schemas (or a schema and a folder of DDL) to get a reviewed migration script. Routines and triggers get a real edit-compile-run loop. All of it rests on one **diff engine** and one **DDL generator per dialect**.

## In scope

- `saveslot-model::diff` and per-dialect `DdlGenerator`
- Create/modify dialogs for all major object kinds, drop with dependency preview
- SQL generator (DDL for selections)
- Virtual foreign keys and virtual columns
- Schema compare and migration script generation
- ER diagrams with export (`saveslot-diagram`)
- Routine and trigger editing with compile diagnostics
- Text diff in the shared `DiffView`; DDL + data export as one script

## Out of scope

- DDL data sources from files (SC-11, Phase 17), except as a compare target here via a temporary parsed model
- PL/pgSQL semantic analysis (Phase 15)

## Work breakdown

### 14.1 Decisions and spikes

- [ ] **ADR: diff semantics.** Identity of objects across sides (by name with rename detection as an opt-in heuristic: same columns + different name → "possible rename" suggestion, never automatic); what counts as a change per kind (normalized defaults, normalized check expressions via the formatter, ignoring column order unless asked).
- [ ] **Spike S19: diagram canvas.** GPUI custom element rendering 200 table boxes with columns and 400 orthogonal edges: pan/zoom at 60 fps, hit testing, culling, text at small zoom levels (switch to names-only below a threshold).
- [ ] **Spike S20: layout.** Layered (Sugiyama) layout: evaluate existing crates (e.g. `layout-rs`, `rust-sugiyama`) vs a SaveSlot implementation (cycle removal → layering → crossing reduction → coordinate assignment → orthogonal edge routing). Target < 2 s for 200 tables, off the UI thread.

### 14.2 DDL generator and diff engine

- [ ] `DdlGenerator` trait per dialect: `create(obj)`, `drop(obj, cascade)`, `alter(change)`, `comment(obj)`, `grant(…)`; options (`IF [NOT] EXISTS`, owner, grants, comments, schema qualification, quoting policy); output formatted by the Phase 11 formatter.
- [ ] Coverage, PG/CRDB: tables (columns, defaults, identity/generated, constraints, partitioning, storage params, RLS), views, materialized views, indexes (method, partial, include, expressions), sequences, schemas, types (enum add value, composite, range), domains, functions/procedures, triggers, extensions, comments, grants. SQLite: tables (with the 12-step table rebuild for unsupported `ALTER`s, generated and shown explicitly), views, indexes, triggers.
- [ ] `diff(left, right, opts) -> Vec<Change>`; `Change { kind: Create | Drop | Alter(Vec<AlterOp>), object, destructive: bool, depends_on }`.
- [ ] Ordering: topological over dependency edges; drops of dependents before alters; views dropped/recreated around column type changes they depend on; FKs added after both tables exist.
- [ ] Destructive classification: drop table/column, type narrowing, `NOT NULL` on existing column, unique on existing data → flagged with explanation.
- [ ] Property test against live databases: random schema pairs (a, b) from a generator → apply `diff(a, b)` DDL to a database at `a` → introspect → equals `b` (modulo normalized fields). Runs nightly on PG and CRDB, per-PR on a small seed set.

### 14.3 Create/modify dialogs (SC-1, SC-2, SC-4)

- [ ] Pattern: dialog edits a *copy* of the model object → `diff(original, edited)` → DDL preview pane updates live → "Execute" runs in a transaction (where `TRANSACTIONAL_DDL`) or warns and runs statement-by-statement → model refresh.
- [ ] Table dialog tabs: Columns (grid with name, type with completion, nullable, default, identity/generated, collation, comment; reorder affects only new tables unless "rebuild" chosen), Keys, Foreign keys (target table/columns pickers, on delete/update), Checks (expression editor with completion), Indexes, Partitioning (PG declarative: method, key, partitions with bounds), Options (unlogged, storage params, tablespace, RLS on/force), Comment.
- [ ] Other dialogs: view/materialized view (definition editor with analysis + column list preview), index (columns, expressions, method, unique, partial predicate, `CONCURRENTLY` toggle which disables the transaction), sequence, schema, enum/composite/domain types, extension (available versions), function/procedure (opens the routine editor, §14.7), trigger, role (stub for Phase 15).
- [ ] Every dialog has "Copy SQL" and "Open in console" instead of executing.

### 14.4 Drop with dependency preview (SC-3)

- [ ] Drop action lists dependents from the model (recursive) and what `CASCADE` would remove; user chooses `RESTRICT` or `CASCADE`; guard rails apply.

### 14.5 SQL generator (SC-5, IO-9)

- [ ] Select any objects (explorer multi-select, a whole schema) → tool window with generated DDL ordered by dependencies, options panel (drops first, `IF NOT EXISTS`, owners, grants, comments, include data as `INSERT`/`COPY`), live regenerate, copy, save to file, open in console.
- [ ] Data inclusion (IO-9) streams through Phase 13 extractors into the same script file.

### 14.6 Virtual foreign keys and columns (SC-6)

- [ ] Declare a virtual FK in the explorer (from column → to table/column) or from a quick action on a join the analysis sees often; stored in workspace `.saveslot/virtual.toml` (user-level file until Phase 17 adds workspaces).
- [ ] Virtual columns: an expression evaluated in the grid query as an extra column (`expr AS name`), read-only.
- [ ] Consumers: FK navigation (Phase 12), join completion (Phase 11), diagrams, dependencies view; virtual items are visually distinct everywhere.

### 14.7 Routine and trigger editing (DBG-2, DBG-3)

- [ ] Routine editor tab: signature header, body editor (PL/pgSQL highlighting via tree-sitter for now), "Compile" runs `CREATE OR REPLACE` in a transaction; server errors map to body line/column (PG `position`/`internal_position` + context).
- [ ] "Run" with a parameter prompt (types from the signature), results in tabs; for procedures with `INOUT`, shows output values.
- [ ] Unsaved/uncompiled indicator; local history of compiled versions (in `saveslot.db` until Phase 17's local history).
- [ ] Triggers and rules use the same flow, with the trigger function opened alongside.

### 14.8 Schema compare and migration (SC-7, SC-8)

- [ ] Compare dialog: left and right each any of: data source schema(s), a saved model snapshot, a folder of `.sql` DDL files (parsed into a temporary model via `saveslot-sql` + a DDL-to-model builder for the supported statements).
- [ ] Result view: tree of objects grouped by status (only left, only right, different, equal hidden by default), per-object side-by-side DDL diff in `DiffView` (text mode), filters by kind and by destructive.
- [ ] Migration script: checkboxes per change (dependencies auto-checked), destructive changes unchecked by default and marked, direction toggle (left → right or right → left), generated script opens in a console (never auto-run), save as file with a header comment listing source, target, and timestamp.
- [ ] Snapshots: "Save model snapshot" of a schema at a point in time (to `saveslot.db`), comparable later.

### 14.9 ER diagrams (SC-9, SC-10)

- [ ] Open from explorer selection or schema ("Show diagram"); include related tables to depth N option.
- [ ] Nodes: table boxes with header (schema.name), columns with PK/FK/unique/nullable markers and types; detail levels: all columns, keys only, names only.
- [ ] Edges: FK and virtual FK, crow's-foot cardinality from nullability/uniqueness; orthogonal routing; highlight a table's edges on hover.
- [ ] Interaction: pan/zoom, drag nodes (positions saved per diagram per workspace), re-layout, select → open/inspect, add/remove tables, mini-map.
- [ ] Export: SVG and PNG (rendered off-screen from the same scene description), Mermaid `erDiagram`, PlantUML, DBML.

### 14.10 DiffView text mode (WS-6)

- [ ] Extend Phase 12's `DiffView` with a text mode: side-by-side and unified, word-level highlights, syntax highlighting, navigation, used by compare, local history (Phase 17), plan comparison (Phase 15).

## Acceptance criteria

1. Live-database diff property test passes nightly on PG and CRDB for 1,000 random schema pairs; SQLite for its supported subset.
2. Adding a column, an FK, and a partial index through the table dialog shows the exact SQL that then runs, and the model refreshes.
3. Dropping a table with three dependent views lists all three before running.
4. Comparing a database to a folder of DDL files generates a migration that, applied to the database, makes a second compare report zero differences.
5. ER diagram of the 200-table subset of the large fixture lays out in < 2 s and pans/zooms at 60 fps; Mermaid export renders in a Mermaid viewer.
6. Compiling a function with a body error underlines the right line in the routine editor.
7. Virtual FK makes FK navigation and join completion work on a schema without real FKs.

## Testing

- Snapshot: DDL output for every object kind and option combination, per dialect.
- Property: diff/apply on live databases (§14.2); `diff(a, a)` is empty for every fixture.
- Unit: dependency ordering on crafted graphs (cycles via FKs resolved by deferring constraint creation).
- UI: dialog → preview consistency (preview text equals executed text, asserted by a fake session).
- Layout: deterministic layout snapshots (positions rounded) for small graphs.

## Subphases

This phase is too large for one change. It is implemented as the subphases below; each has its own checklist, tests and acceptance. The criteria above are met when all of them are done.

| Subphase | Scope | Depends on | Size |
|---|---|---|---|
| [14a](phase-14a-spikes-and-adrs.md) | Spikes S19 (canvas), S20 (layout); ADR for diff semantics | Phases 10, 11, 13 | M |
| [14b](phase-14b-diff-engine.md) | Diff engine: changes, ordering, destructive classification | 14a | L |
| [14c](phase-14c-ddl-postgres.md) | DDL generator for PostgreSQL and CockroachDB; live diff property test | 14b | XL |
| [14d](phase-14d-ddl-sqlite.md) | DDL generator for SQLite, table rebuild | 14c | M |
| [14e](phase-14e-table-dialog.md) | Table dialog and the dialog pattern (SC-1, SC-4) | 14d | L |
| [14f](phase-14f-drop-preview.md) | Drop with dependency preview (SC-3) | 14d | S |
| [14g](phase-14g-routine-editor.md) | Routine and trigger editing (DBG-2, DBG-3) | Phase 11 | L |
| [14h](phase-14h-object-dialogs.md) | Other object dialogs (SC-2, SC-4) | 14e, 14f, 14g | L |
| [14i](phase-14i-sql-generator.md) | SQL generator, DDL with data (SC-5, IO-9) | 14d | M |
| [14j](phase-14j-diffview-text.md) | `DiffView` text mode (WS-6) | Phase 12 | M |
| [14k](phase-14k-schema-compare.md) | Schema compare, snapshots, migration script (SC-7, SC-8) | 14d, 14j | L |
| [14l](phase-14l-virtual-keys.md) | Virtual foreign keys and columns (SC-6) | Phases 11, 12 | M |
| [14m](phase-14m-diagram-engine.md) | `saveslot-diagram`: scene, layout, export (SC-9, SC-10) | 14a, 14l | L |
| [14n](phase-14n-diagram-canvas.md) | Diagram view (SC-9) | 14m | L |

Suggested order: 14a → 14b → 14c → 14d, then 14e, 14f, 14g → 14h, with 14i, 14j → 14k. 14l → 14m → 14n can run alongside once 14a is done. Each user-visible subphase adds its own section to `docs/user/schema-tools.md` (routines: `docs/user/routines.md`).

## Risks

- **Diff correctness** is safety-critical (roadmap V5): never auto-run, destructive opt-in, property tests against real databases.
- **SQLite ALTER limitations:** table rebuild scripts are generated explicitly and labeled; users see every step.
- **Diagram performance:** S19 decides scope; fallback is names-only rendering beyond a node count.

## Definition of done

Acceptance criteria green; `docs/user/schema-tools.md` (dialogs, generator, compare, diagrams, virtual FKs) and `docs/user/routines.md` written.
