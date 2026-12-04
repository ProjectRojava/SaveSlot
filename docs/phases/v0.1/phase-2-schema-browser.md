# Phase 2: Schema Browser

| | |
|---|---|
| **Depends on** | Phase 1 |
| **Unblocks** | Phases 3, 4, 5 |
| **Size** | M |
| **Design refs** | [§4.2 PG vs CRDB](../../design.md#42-postgresql-vs-cockroachdb-differences-that-matter-to-us), [§6.4 Session topology](../../design.md#64-session-topology), [§7.3 Introspection](../../design.md#73-introspection), [§11 UI](../../design.md#11-ui-design) |

## Goal

After connecting, the user sees a navigable, filterable tree of databases → schemas → tables / views / materialized views (+ partitions). Opening an object creates a workspace tab, which later phases fill with data, structure, and DDL.

## In scope

- Dialect module and introspection queries (databases, schemas, relations, estimated row counts)
- Per-database metadata sessions and the database switcher
- `SchemaCache` with invalidation
- Sidebar schema tree (GPUI Kit `Tree`), filter, context menu
- Workspace tab system (open, close, reorder, reuse)

## Out of scope

- Column, index, and constraint details (Phase 5). The tree stops at relations.
- Functions, sequences, types, extensions, and roles in the tree (post-0.1, though the tree model should allow adding them later)

## Work breakdown

### 2.1 Dialect layer (`saveslot-pg::dialect`)

- [ ] `enum Dialect { Postgres(Version), Cockroach(Version) }` built from `ServerInfo`.
- [ ] Each introspection query is resolved through `dialect.sql(QueryId)`, which returns `&'static str` from `include_str!("queries/{pg,crdb}/…sql")`, with the CRDB file falling back to PG when absent.
- [ ] A unit test asserts that every `QueryId` has a PG file. A CI integration test executes each query against each server version.

### 2.2 Introspection queries

- [ ] `list_databases`: name, owner, comment, `is_system` (PG: `template*`, `postgres` flagged as default, not hidden; CRDB: `system`, `defaultdb`, `postgres`).
- [ ] `list_schemas`: name, owner, `is_system` (`pg_catalog`, `information_schema`, `pg_toast*`, `pg_temp_*`, `crdb_internal`, `pg_extension`).
- [ ] `list_relations(schema)`: name, kind (`table`, `partitioned_table`, `view`, `materialized_view`, `foreign_table`), `parent` (for partitions), estimated rows, comment, and `has_row_identity: Option<bool>` (computed cheaply if possible; otherwise Phase 5 fills it).
- [ ] `estimate_rows(table)`: PG uses `reltuples` (treat `-1` as unknown); CRDB uses table statistics (`NULL` if there are no stats yet).
- [ ] Every query is parameterized by schema/table name. There is no string concatenation.

### 2.3 Session management per database

- [ ] `ProfileConnections` holds `HashMap<DatabaseName, SessionHandle>` for metadata sessions, opened lazily when a database node is expanded.
- [ ] Enforce the per-profile session cap (default 8, from settings). When the cap is reached, close the least-recently-used idle metadata session, and if none can be closed, show a notice.
- [ ] Database switcher in the toolbar = expand + scroll to that database in the tree.

### 2.4 Schema cache

- [ ] `SchemaCache` keyed by `(profile, database)` → schemas → relations, with a `loaded_at` per node.
- [ ] Invalidation hooks: manual refresh (node or whole DB, the `Refresh` action on `F5`), the `DdlExecuted { database }` event (emitted by `QueryTab` in Phase 4; `SchemaSidebar` subscribes via `cx.subscribe`), and `RowsChanged { table }` (estimate only, Phase 6).
- [ ] The cache lives in the `ProfileConnections` entity, so every view of that profile sees the same data. Views call `cx.observe` on it to re-render after loads.
- [ ] No time-based auto-refresh in v0.1.

### 2.5 Schema tree (sidebar)

- [ ] `SchemaSidebar` entity inside a GPUI Kit `Sidebar`, rendering a GPUI Kit **`Tree`** (`TreeState` + `TreeItem`s) with a custom row renderer (`ListItem` with an `Icon`, label, and badge).
- [ ] Map `SchemaCache` → `TreeItem`s with stable ids (`db/schema/kind/name`) so expansion and selection survive refreshes. Rebuild with `TreeState::set_items` after each load.
- [ ] Node hierarchy: Database → Schema → group folders (Tables, Views, Materialized Views, Foreign Tables) → Relation → Partitions (collapsed by default).
- [ ] Lazy expansion: expanding a node starts a load (`cx.spawn` → metadata session) and shows a `Spinner` child row. Unloaded nodes get a single placeholder child so they show an expand arrow. Check in Phase 0/early Phase 2 that `Tree` exposes an expand event for this; if not, handle expansion in the row renderer's click handler. Errors show inline in the node with retry.
- [ ] System databases and schemas go in a collapsed "System" group, with a setting to show them inline.
- [ ] **Filter box** (GPUI Kit `Input` above the tree; `FocusSidebarFilter` action on `Ctrl+F`): substring/fuzzy match across already-loaded nodes, auto-expands matching ancestors, and highlights the match. Note: it does not trigger loads, and a hint says "Expand a schema to search inside it". Optionally, add a "Search all" action that loads all relations for the current database.
- [ ] Badges: estimated row count (`≈12k`), and a lock icon for non-editable relations once known.
- [ ] Keyboard: `Tree`'s built-in navigation (arrows, Enter) in the `Sidebar` key context. Left/right collapse/expand if not built in. Enter dispatches `OpenRelation`.
- [ ] Context menu via `ContextMenuExt::context_menu` on each row, with action-bound items (so shortcuts show automatically): Open data, Open structure, Copy name, Copy qualified name (clipboard via `cx.write_to_clipboard`), `SELECT * …` in a new query tab (Phase 4 wires it), Refresh.
- [ ] Resizable sidebar width (`h_resizable` panel), persisted in `state.json`.

### 2.6 Workspace tabs

- [ ] The `Workspace` entity owns an ordered list of tab entities (`Entity<TableTab>` / `Entity<QueryTab>`, each with id, title, dirty flag) and renders them with GPUI Kit `Tabs`. It supports close (middle-click, ×, and the `CloseTab` action on `Ctrl+W`), reorder, and overflow scroll.
- [ ] Opening an already-open relation focuses its tab instead of duplicating it.
- [ ] Table tab sub-views: **Data | Structure | DDL** (each shows a "coming in phase N" placeholder until implemented).
- [ ] Tab state survives switching tabs, because the entities stay alive while their tab exists (but not app restarts in v0.1).

## Acceptance criteria

1. Connect to PG: the default database expands to show its schemas. `public` lists tables, views, and mat views from the fixtures with row estimates. Partitions nest under their parent.
2. Connect to CRDB: the same fixture schema shows correctly. `crdb_internal` and similar appear only under "System". The `system` database is grouped as system.
3. Expand a second database on PG: a new metadata session opens (visible in the status bar session count), and its tree loads.
4. Filtering for "ord" in a DB with 500 tables highlights matches and auto-expands within 50 ms.
5. `F5` on a schema reloads it. A table created externally appears after refresh.
6. Opening the same table twice focuses the existing tab.
7. An introspection error (e.g. permission denied on a schema) shows inline at that node, and other nodes still work.

## Testing

- Integration: every dialect query against all CI server versions, with assertions on fixture objects (names, kinds, partition parents, system flags).
- A fixture with **500 generated tables** (`dev/fixtures/10_many_tables.sql`) for performance checks.
- Permission fixture: a role without `USAGE` on one schema.
- Unit: cache → tree item mapping, filter matching, cache invalidation logic, and LRU session eviction.
- UI (GPUI test harness): expand → load → items present, `DdlExecuted` marks stale, `OpenRelation` on an open table focuses the existing tab.

## Risks

- **CRDB `pg_class` / `pg_inherits` coverage for partitions** differs. CRDB partitioning is not inheritance-based, so for CRDB the "partitions" level may simply be absent. Accept that and document it.
- **Very large schemas** (10k+ tables): GPUI Kit's docs don't say whether `Tree` is virtualized. Test with the 500-table fixture and a generated 10k-table schema. If it's slow, render the flattened tree with `v_virtual_list` (fixed row height) instead. The cache-to-items mapping stays the same.
- **`Tree` API gaps** (lazy-load hooks, badges, per-row context menu): fall back to a flattened `v_virtual_list` with SaveSlot's own expand/collapse state, which is small and well-understood.

## Definition of done

The acceptance criteria pass on all CI DB versions, and every introspection query has an integration test.
