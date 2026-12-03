# ADR-006: Schema browser (Phase 2)

- **Status:** Accepted

## Decisions

- **Tree widget:** a flattened `Vec<TreeRow>` (built by `saveslot_core::build_rows`) rendered with GPUI's virtualised `uniform_list`,
  instead of GPUI Kit's `Tree`. This is the fallback named in the phase risks: we need lazy-load hooks, spinner/error child rows, badges
  and per-row context menus, and a flat model keeps ids (`db:x/schema:y/rel:z`) and expansion trivially stable across refreshes. The
  model is pure data and unit-tested (filtering, system folding, partitions, staleness) without GPUI.
- **Dialect:** `saveslot-pg::dialect` embeds `queries/{pg,crdb}/*.sql` with `include_str!`; CockroachDB falls back to the PG file when it
  has none (only `list_schemas`). All names are bound as `$n` parameters through the extended protocol; every column is cast `::text`.
- **CockroachDB row estimates:** `crdb_internal.table_row_statistics` is blocked for ordinary sessions
  ("Access to crdb_internal and system is restricted"), so estimates come from `[SHOW TABLES]` (`estimated_row_count`, current database,
  all schemas). Views report no estimate. CRDB has no inheritance-based partitions, so partitions never appear there.
- **System objects:** per spec (`system`, `defaultdb`, `postgres` on CRDB; `template*` on PG; `pg_catalog`, `information_schema`,
  `crdb_internal`, `pg_extension`, `pg_toast*`, `pg_temp_*` schemas). The **connected** database is pinned inline even if it is a system
  one, otherwise a default CockroachDB connection (`defaultdb`) would hide everything in a folded folder.
- **Sessions:** `ProfileConnections` keeps one lazily opened metadata session per database (default cap 8), closes the least-recently-used
  idle one at the cap, and emits a notice when none can be closed (`pick_eviction`, unit-tested).
- **Invalidation:** `Load::Loaded { stale }` keeps showing old data while expanded nodes reload. Hooks: `ddl_executed(db)` (Phase 4),
  `rows_changed` (Phase 6), `F5`. No time-based refresh.

## Not done / deviations

- **Permission fixture:** `pg_class` lists relations regardless of schema `USAGE`, so a role without `USAGE` produces no introspection error. The inline error
  path is covered by a test that breaks one database's session instead.
- No setting UI yet for "show system objects inline" (the option exists in the tree builder) and no lock badge (row identity is a Phase 5 fact).
- Tab reorder is keyboard/action based (`Ctrl+Shift+PageUp/PageDown`), not drag and drop.
- Filter rebuild over 502 tables measured ≈9 ms in a debug build.
