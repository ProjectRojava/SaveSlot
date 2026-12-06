# ADR-017: Engines, capabilities and dialects

- **Status:** Accepted. Part of Phase 10 (10.1, 10.2). Replaces `ServerInfo.flavor`; `ServerFlavor` stays only as the profile's *expected* flavor for connect-error hints.

## Context
v0.1 branched on `ServerFlavor { Postgres, Cockroach }` wherever the two differed, including in the UI. Adding SQLite (and later MySQL/MariaDB) that way would spread engine checks across every view.

## Decision
- `saveslot-core::EngineKind { Postgres, Cockroach, Sqlite, MySql, MariaDb }` names the engine. Profiles store it (`engine`, omitted for PostgreSQL so old files load unchanged). PostgreSQL and CockroachDB share one driver, so a wire profile always says `postgres` and the session detects CockroachDB on connect. MySQL and MariaDB have no driver yet and report no capabilities.
- `Capabilities` is a small bit set (no new dependency) describing what an engine supports: `NETWORK`, `LOCAL_FILE`, `TRANSACTIONS`, `SAVEPOINTS`, `ISOLATION_LEVELS`, `REPEATABLE_READ`, `MULTIPLE_DATABASES`, `SCHEMAS`, `SERVER_CANCEL`, `STATEMENT_TIMEOUT`, `COMMENTS`, `RETURNING`, `UPDATE_DEFAULT`, `ROLES`, `NOTICES`, `MATERIALIZED_VIEWS`, `PARTITIONS`, `SNAPSHOT_READS`. `ServerInfo` carries `engine` and `capabilities`.
- **The UI branches on capabilities, never on the engine kind.** Examples: the isolation picker lists `Isolation::available(capabilities)`; the export dialog offers the snapshot read when `SNAPSHOT_READS` is set; the connection form shows Server/TLS/Route for `NETWORK` and a File section for `LOCAL_FILE`; the status bar shows the file instead of `user@database` and TLS for `LOCAL_FILE`. The engine's name is only a label (`EngineKind::display_name`).
- `scripts/check-deps.sh` fails on `EngineKind::` or `ServerFlavor::` in `saveslot-app` outside an allow-list: the connection form and its model (where the engine is profile data), `connect.rs` (error hints for the expected flavor) and test modules.
- SQL *shape* is the `Dialect` trait in `saveslot-core` (`dialect_for(engine)`): identifier quoting, case folding, the text form of a value (`text_expr`), placeholders (`typed_param`, `text_param`), literals for the copyable script, the default schema, type names, the read-only session statement and the `EXPLAIN` form. `build_page_query`, `build_count_query` and the edit planner take a dialect; `EditPlan` records the engine it was planned for. Catalog queries stay in the drivers (the PostgreSQL-wire ones are `saveslot-pg::catalog`).
- Values travel as text with `$n` placeholders on every engine (ADR-003). PostgreSQL-wire engines cast in SQL (`$n::text::<type>`). SQLite binds the text and lets the column's affinity convert it, because a `CAST` silently turns invalid input such as `abc` into `0`; this is a deliberate deviation from the phase plan, which proposed `CAST(? AS <affinity>)`.

## Consequences
- A new engine adds an `EngineKind`, a capability set, a `Dialect` and a driver; views need no change unless a new capability is introduced.
- `UPDATE … SET col = DEFAULT` is refused by the planner on engines without `UPDATE_DEFAULT` (SQLite) with a "column not writable" message, before anything runs.
- Decided for Phase 10: `estimate_rows` and `ddl_for(object)` stay in the drivers. Both need a live session or catalog queries, which the pure `Dialect` must not have; the page query builder already takes the dialect. The object model, explorer and search (10.5–10.8, spikes S12/S13) are in ADR-019 to ADR-021.
