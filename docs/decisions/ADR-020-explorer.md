# ADR-020: The explorer: flat rows, live data kept out of the model, explicit edits

- **Status:** Accepted. Phase 10.7. Builds on ADR-019 (object model) and ADR-017 (capabilities).

## Context
The explorer replaces the v0.1 schema tree. It must open instantly from the cached model, stay usable
with tens of thousands of objects, and add object tools (source, documentation, dependencies, sizes,
comments, jobs) without turning the sidebar into a second driver.

## Decision
- **Flat rows, pure builder.** `saveslot_model::build_data_source` turns the loaded models plus the
  expansion state into a flat `Vec<ExplorerRow>`; the sidebar renders it with a virtualised list. Expansion
  state is a set of stable path ids, so it survives refreshes. The builder is pure and unit-tested; the
  sidebar never queries the server itself, it asks `ProfileConnections` to load a model.
- **Live data stays out of the model.** Sizes and row estimates (Info tab, quick documentation), ranges
  and the job list change with every write or by the second. They are read when shown and never stored,
  so a restored model cannot show stale numbers. Jobs get a node (`NodeKind::Jobs`, only where
  `Capabilities::JOBS` is set) that opens a tab; only regions and changefeeds, which are slow-changing
  database objects, are part of the cached model.
- **Comments are read from `Structure` up.** They are one cheap query per schema and the explorer shows
  them (quick documentation, comment editor). On CockroachDB the comment functions cost about 10 ms per row,
  so the queries join `pg_description` on the `pg_class` catalog oid instead.
- **Explorer edits go through a preview.** `COMMENT ON` is built by `saveslot_model::comment_on_sql`
  (identifiers quoted, the text as a literal), shown in full, and runs only on an explicit Run (plus the
  production confirmation). Job control builds `PAUSE|RESUME|CANCEL JOB <n>` in the driver from a parsed
  number and asks for confirmation first. Read-only profiles refuse at the session.
- **Opt-in breadth.** Only the current database is listed until "show all databases" is on (saved per
  profile); each opened database gets its own metadata session. System schemas are read from the server only
  while "show system objects" is on.
- **Per-schema levels are saved per profile** (`levels:<profile id>` in `saveslot.db`) and win over the
  count-based default. A level lower than what is stored does not discard the deeper data.

## Consequences
- The sidebar can be tested without a server (builder tests) and with one (wiring tests).
- Anything shown in the explorer that changes faster than a schema is fetched on demand and costs a query
  each time the panel opens.
