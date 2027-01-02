# SaveSlot: Road to v0.10 (Design Document)

| | |
|---|---|
| **Status** | Draft |
| **Target release** | v0.10.0 (still a beta: SaveSlot stays at 0.x, §11.1) |
| **Builds on** | [v0.1 beta design](design.md) and its [phase plan](README.md#implementation-phases) |
| **Benchmark** | JetBrains DataGrip: feature parity on the workflows SaveSlot supports |
| **Databases in scope** | PostgreSQL, CockroachDB (Tier 1); SQLite, MySQL, MariaDB (Tier 2) |
| **Last updated** | 2026-12-13 |

---

## 1. Summary

v0.1 beta makes SaveSlot a fast, safe replacement for `psql` plus a spreadsheet: connect, browse, view and edit table data, run SQL, export. v0.10 makes it a **full database IDE**, matching DataGrip feature for feature on the workflows a developer or DBA uses every day:

- an editor that *understands* SQL against the live schema (completion, resolution, inspections, quick fixes, refactoring, formatting, navigation),
- a complete database object model with every object kind, its source, and its dependencies,
- a professional data editor (foreign-key navigation, aggregates, transposed and tree views, value editors, charts, geo),
- schema tooling (create/modify dialogs with DDL preview, ER diagrams, schema compare and migration scripts),
- data movement (import wizard, a dozen export formats, cross-database copy, dump/restore),
- query performance tooling (visual `EXPLAIN`/`EXPLAIN ANALYZE`, plan comparison),
- administration (roles and grants, server activity, locks),
- an IDE shell (dockable tool windows, Search Everywhere, files and scratches, local history, keymaps, themes),
- connectivity for real infrastructure (SSH tunnels, proxies, cloud IAM auth).

It stays what v0.1 set out to be: native Rust, GPU-rendered with GPUI, AGPL-3.0, no telemetry, and safe by default on production databases.

## 2. What "as feature-rich as DataGrip" means

DataGrip supports dozens of engines. SaveSlot does not try to match that count for v0.10. The target is:

> **For every engine SaveSlot supports, a DataGrip user finds the same capability, reached in a comparable number of steps, at equal or better speed.**

Four principles decide trade-offs:

1. **Depth before breadth.** Tier 1 engines (PostgreSQL, CockroachDB) get every feature. Tier 2 engines (SQLite, MySQL, MariaDB) get the core feature set and grow toward Tier 1 after v0.10. A new engine never ships half-working in the editor or grid.
2. **Native speed is a feature.** Every feature has a latency budget (§9). A feature that blocks the UI thread does not ship.
3. **Safe by default.** Production-tagged data sources get guard rails that DataGrip leaves to the user: confirmation for unbounded `UPDATE`/`DELETE`, `DROP`, and `TRUNCATE`; read-only enforced at the session level; every generated change is previewed as SQL before it runs.
4. **Your data stays yours.** No telemetry. Every network call that is not to the user's own database (update check, map tiles) is opt-in and visible in settings. Config is human-readable TOML.

Where SaveSlot deliberately *exceeds* DataGrip (production guard rails, server activity and locks, CockroachDB-specific tooling), it is marked **SaveSlot extra** in the feature tables.

## 3. Goals and non-goals for v0.10

### 3.1 Goals

1. Every capability in the parity tables (§7) marked for a milestone up to and including v0.10 ships and passes its acceptance criteria.
2. Tier 1 engines (PostgreSQL, CockroachDB) at full feature depth. Tier 2 engines (SQLite, MySQL, MariaDB) at the core feature set defined in §4.
3. A SQL language engine with error-tolerant parsing and schema-aware analysis for every supported dialect (§6.5).
4. Builds for macOS, Windows and Linux on GitHub. Signing, automatic updates and package managers moved to a later version (§11.2).
5. Stability promises from v0.10 onward: config and workspace formats, action names (for keymaps), and the extractor template API are versioned and migrated, never broken silently (§11.4).

### 3.2 Non-goals for v0.10

- **Engine count parity.** SQL Server, Oracle, ClickHouse, DuckDB, Redshift, Snowflake, BigQuery, and NoSQL stores (MongoDB, Redis, Cassandra) come after v0.10 (§14).
- **A full version-control client.** SaveSlot shows Git status in the file tree and change markers in the editor gutter. Commits, branches, and merges stay in the user's Git tool.
- **A general plugin API.** v0.10 has *declarative* extension points (extractor templates, live templates, external tools, themes, keymaps). A WASM plugin API is after v0.10.
- **Routine debugging on Tier 2 engines.** Recording and replaying a PL/pgSQL run is for PostgreSQL only (DBG-1, v0.10).
- **Team or cloud features.** No shared server, accounts, or settings-sync service. Settings export/import to a file is supported.
- **Localization.** UI strings are externalized (Fluent) from v0.2 so translation is possible later, but v0.10 ships English only.
- **An AI assistant.** Parked and not scheduled (§7.14, §14); the plan is kept in [Parked: AI assistant](phases/later/ai-assistant.md).

## 4. Engine support tiers

| Capability group | Tier 1: PostgreSQL, CockroachDB | Tier 2: SQLite, MySQL, MariaDB |
|---|---|---|
| Connect, TLS, SSH, read-only | Yes | Yes (SQLite: file open modes instead of network) |
| Object model and explorer | All object kinds | Tables, views, columns, keys, indexes, triggers, routines (MySQL/MariaDB) |
| Data grid, editing, all grid features | Yes | Yes |
| Language engine: completion, resolution, formatting | Yes | Yes |
| Inspections and refactorings | Full set | Engine-agnostic subset |
| Import, export, cross-source copy | Yes | Yes |
| Dump/restore integration | PostgreSQL: `pg_dump`/`pg_restore`; CockroachDB: `BACKUP`/`RESTORE`/`EXPORT` jobs (IO-7, IO-8) | `mysqldump`/`mysql`; SQLite backup API via the driver |
| Modify dialogs, SQL generator | Yes | Yes |
| ER diagrams, schema compare | Yes | Yes |
| Visual explain | Yes | MySQL/MariaDB `EXPLAIN FORMAT=JSON`; SQLite `EXPLAIN QUERY PLAN` |
| Roles and grants | Yes | MySQL/MariaDB only |
| Server activity, locks, cancel/kill | Yes | MySQL/MariaDB only |
| Recorded routine runs | PostgreSQL | No |

**PostgreSQL-compatible services** (Neon, Supabase, Amazon RDS/Aurora PostgreSQL, Google Cloud SQL and AlloyDB, Azure Database for PostgreSQL, YugabyteDB YSQL, Timescale) connect through the PostgreSQL driver. The ones with cloud IAM auth get dedicated auth options (CN-9). Compatibility is "best effort, bugs fixed" except RDS/Aurora, Cloud SQL, and Azure, which join the CI matrix (§10).

## 5. Parity at a glance

| Area | DataGrip reference capability | SaveSlot at v0.10 | Milestone |
|---|---|---|---|
| Connectivity | Many auth methods, SSH/SSL/proxy, data source groups, driver settings | Parity for supported engines; Kerberos/GSSAPI after v0.10 | v0.2 |
| Sessions and transactions | Auto/manual commit, isolation levels, attach console to session | Parity | v0.2 |
| Database Explorer | Every object kind, filtering, introspection levels, quick doc | Parity, plus dependency graph view | v0.3 |
| Navigation and search | Go to object/file/symbol, Search Everywhere, find usages, full-text data search | Parity | v0.3, v0.6, v0.8 |
| Code editor | Context-aware completion, resolution, inspections, quick fixes, formatter, refactoring, live templates | Parity for supported dialects | v0.4, v0.8 |
| Query execution | Consoles, parameters, execution in files, result pinning, output log | Parity | v0.4 |
| Data editor | Sort/filter (server and local), FK navigation, aggregates, transpose, value editors, bulk edit, compare | Parity, plus production guard rails | v0.5 |
| Visualization | Result charts, geo viewer, visual explain | Parity | v0.5, v0.8 |
| Import/export | Many export formats, scripted extractors, CSV/Excel import, cross-source copy, dump/restore | Parity (extractors are templates, not Groovy/JS scripts) | v0.6 |
| Schema tooling | Create/modify dialogs, SQL generator, diagrams, schema compare + migration | Parity | v0.7 |
| Query performance | Explain plan tree/diagram, flame graph | Parity, plus plan comparison | v0.8 |
| Administration | Roles in explorer, modify grants | Parity, plus server activity and locks (SaveSlot extra) | v0.8 |
| Routine debugging | PL/pgSQL debugger | Record a run, then step through it; no live pause | v0.10 |
| Workspace | Projects, attached folders, scratches, local history, VCS integration | Projects, files, scratches, local history, Git status (no full VCS client) | v0.9 |
| AI | AI assistant | Parked: opt-in, bring your own provider, schema-scoped consent, when scheduled | Not scheduled |
| Customization | Keymaps, themes, code style, plugins | Keymaps, themes, code style, templates, external tools; no plugin API | v0.10 |

## 6. Architecture evolution

v0.1's architecture (design.md §5–§7) holds: GPUI + GPUI Kit UI, a dedicated tokio runtime per driver family, session actors, text-protocol values, all dialect logic behind one trait. v0.10 adds six pieces: a capability model for multiple engines, a typed value layer, a persisted object model, a language engine, a background task system, and an IDE-style shell.

### 6.1 Workspace layout at v0.10

```
crates/
├── saveslot-core/        # model types, Driver/Session traits, capabilities, typed values, errors
├── saveslot-model/       # NEW: database object model, serialization, diff engine, DDL generation trait
├── saveslot-sql/         # NEW: lexer, resilient parser, CST (rowan), per-dialect grammars
├── saveslot-lang/        # NEW: semantic analysis: scopes, resolution, types, completion,
│                         #      inspections, quick fixes, formatter, refactorings. No UI deps.
├── saveslot-net/         # NEW: SSH tunnels (russh), HTTP/SOCKS proxies, cloud IAM token providers
├── saveslot-pg/          # PostgreSQL + CockroachDB driver and dialects
├── saveslot-sqlite/      # NEW (v0.3): rusqlite-based driver on a blocking thread pool
├── saveslot-mysql/       # NEW (v0.9): MySQL + MariaDB driver and dialects
├── saveslot-transfer/    # NEW: import, export extractors, cross-source copy, dump/restore runners
├── saveslot-diagram/     # NEW: ER and plan graph layout (Sugiyama), SVG/PNG/Mermaid/PlantUML export
├── saveslot-store/       # config TOML, keychain, local SQLite database (§6.7)
└── saveslot-app/         # GPUI + GPUI Kit application
```

**Dependency rule (extends v0.1's):** `saveslot-sql` and `saveslot-lang` depend only on `saveslot-core` and `saveslot-model`. They never touch a driver, a runtime, or GPUI. That keeps the language engine testable in microseconds and leaves the door open to shipping it as an LSP server after v0.10 (§14).

### 6.2 Multiple engines: drivers, dialects, capabilities

v0.1 has one driver (`saveslot-pg`) and a `Dialect` with two flavors. v0.10 generalizes:

```rust
pub trait Driver: Send + Sync {
    fn kind(&self) -> EngineKind;                       // Postgres, Cockroach, Sqlite, MySql, MariaDb
    fn capabilities(&self, server: &ServerInfo) -> Capabilities;
    async fn connect(&self, profile: &ConnectionProfile, target: &Target, auth: AuthMaterial)
        -> Result<Box<dyn Session>, DbError>;
}

bitflags! {
    pub struct Capabilities: u64 {
        const SCHEMAS            = 1 << 0;   // namespaces inside a database
        const MULTI_DATABASE     = 1 << 1;   // cross-database references
        const TRANSACTIONAL_DDL  = 1 << 2;
        const RETURNING          = 1 << 3;
        const COPY_PROTOCOL      = 1 << 4;
        const SERVER_CANCEL      = 1 << 5;
        const EXPLAIN_JSON       = 1 << 6;
        const EXPLAIN_ANALYZE    = 1 << 7;
        const ROLES              = 1 << 8;
        const ACTIVITY_VIEW      = 1 << 9;
        const ROUTINE_DEBUGGER   = 1 << 10;
        const READ_ONLY_SESSION  = 1 << 11;
        const SAVEPOINTS         = 1 << 12;
        // ...
    }
}
```

- **The UI branches on capabilities, never on engine kind.** A feature checks `caps.contains(EXPLAIN_ANALYZE)` and hides or disables itself with a reason. This replaces v0.1's rule "the UI never branches on flavor" with something that scales to five engines.
- **`Dialect`** grows from a handful of overrides into the per-engine knowledge base: identifier quoting and case folding, type system (names, aliases, categories, literal syntax), DDL generation for every object kind, `EXPLAIN` invocation and output parsing, keyword lists and grammar selection for `saveslot-sql`, and type mapping to other dialects (for cross-source copy).
- **SQLite** is the second driver on purpose (v0.3). It is embedded, file-based, has no schemas or roles, and is synchronous. If the abstractions survive SQLite, they will survive MySQL. `rusqlite` runs on a dedicated blocking thread pool behind the same session actor interface, so the UI cannot tell the difference.
- **Conformance suite:** a shared test crate runs the same behavioral tests (introspection, paging, editing, transactions, cancel, export round-trip) against every driver. A new engine is "supported" only when it passes the suite.

### 6.3 Typed value layer

v0.1 stores every cell as text, which is right for lossless display and round-trip editing. v0.10 features need *typed* values: local sort and filter, the aggregate view, charts, numeric formatting, import type inference, and cross-engine copy.

Design: **text stays the source of truth; types are derived lazily.**

```rust
pub enum Cell { Null, Text(Box<str>) }                    // unchanged storage, ~16 bytes

pub enum Value<'a> {                                      // borrowed, parsed on demand
    Bool(bool), Int(i64), BigInt(&'a str), Decimal(Decimal), Float(f64),
    Text(&'a str), Bytes(Cow<'a, [u8]>), Uuid(Uuid),
    Date(NaiveDate), Time(NaiveTime), Timestamp(NaiveDateTime), TimestampTz(DateTime<FixedOffset>),
    Interval(Interval), Json(&'a str), Array(ArrayView<'a>), Geometry(GeomView<'a>),
    Other(&'a str),                                       // unknown types stay text
}
```

- `TypeCategory` (from the dialect, e.g. PostgreSQL's `pg_type.typcategory`) picks the parser. Unknown and extension types stay `Other(text)` and still display and edit correctly.
- Parsing is per-column, on demand, and cached in the grid's visible window only. A 100k-row result never materializes a second copy.
- Writes still go through text parameters with explicit casts (design.md §7.2), so editing stays lossless even when the typed view is lossy (e.g. a `numeric` beyond `Decimal` range is `BigInt(&str)`, never rounded).

### 6.4 Database object model and introspection

v0.1 introspects lazily into a per-session cache. DataGrip-class features (completion over thousands of tables, offline browsing, schema compare, find usages in routine sources, diagrams) need a **complete, persisted, queryable model**.

**Model (`saveslot-model`):**

- A typed graph: `DataSource → Database → Schema → {Table, View, MaterializedView, ForeignTable, Sequence, Function, Procedure, Aggregate, Type, Domain, Collation, Operator, Trigger, EventTrigger, Rule, Policy, Extension, ForeignDataWrapper, Server, Publication, Subscription, …}`, with `Column`, `Index`, `Constraint`, `Partition`, `Grant`, and `Comment` children.
- CockroachDB adds `Region`, zone configurations, `Changefeed` jobs, and `Job`. SQLite and MySQL/MariaDB map to the subset they have (MySQL "databases" are presented as schemas under one database node, as DataGrip does).
- Every object has a stable `ObjectId` (engine OID where one exists, otherwise a qualified-name path), its source text where the engine has one (view definition, routine body, trigger body), and dependency edges (from `pg_depend`/`pg_rewrite`, `information_schema` views, or parsed source).

**Introspection levels** per data source, per schema (DataGrip has the same idea):

| Level | Loads | Default for |
|---|---|---|
| 1 Names | Object names and kinds | Schemas with > 2,000 objects |
| 2 Structure | + columns, keys, indexes, constraints | Everything else |
| 3 Sources | + routine/view/trigger bodies, grants, comments | Schemas the user opens or pins |

**Persistence:** the model is cached on disk per data source (postcard-encoded blobs in the local database, §6.7), so the explorer and completion work instantly on startup and while offline. Every node records when it was introspected.

**Freshness:**

- After DDL runs in any SaveSlot session, the affected schema is re-introspected (the parser identifies which objects the DDL touched).
- On reconnect and on a configurable interval (default: off), SaveSlot runs a cheap *fingerprint* query per schema and re-introspects only schemas whose fingerprint changed. PostgreSQL fingerprint: object count plus max `xmin` age over `pg_class`, `pg_proc`, `pg_type`, `pg_constraint` in that namespace. CockroachDB: descriptor versions from `crdb_internal`. Phase spike confirms each is reliable enough; the fallback is manual refresh only.
- Large catalogs introspect in the background task system (§6.6) with progress, one schema at a time, cancelable.

**Diff engine:** `model::diff(left, right, options) -> Vec<Change>` compares two models (or a model and a DDL script parsed into a model). It is the foundation for schema compare (SC-7), migration script generation (SC-8), and modify dialogs (SC-1..SC-4), which compute "model as edited" minus "model as is". Changes are ordered for execution by a topological sort over dependency edges, with drops before creates where a dependency requires it.

### 6.5 SQL language engine

This is the largest new system and the one that makes SaveSlot an IDE rather than a client. It is designed after rust-analyzer: resilient parsing into a lossless syntax tree, then on-demand semantic analysis.

**Parser (`saveslot-sql`)**

- Hand-written recursive-descent parser per dialect family, emitting events into a [`rowan`](https://crates.io/crates/rowan) green tree (lossless CST: every byte of input, including whitespace and comments, is in the tree).
- **Error-tolerant:** an incomplete statement (`SELECT u. FROM users u`) still produces a tree with an error node at the gap, so completion and highlighting keep working while the user types.
- Grammar coverage is staged. Full coverage for DML (`SELECT` with CTEs, window functions, `LATERAL`, set operations, `INSERT … ON CONFLICT`, `UPDATE … FROM`, `DELETE … USING`, `MERGE`, `RETURNING`) and common DDL. Statements outside coverage parse as an *opaque statement* node: they still run, split, and highlight lexically; only semantic features are unavailable inside them.
- Dialects: PostgreSQL (base), CockroachDB (extends PG: `UPSERT`, `AS OF SYSTEM TIME`, hash-sharded indexes, regions, `SHOW …`), SQLite, MySQL/MariaDB (backticks, `LIMIT a, b`, `ON DUPLICATE KEY UPDATE`, delimiter-aware splitting for routine bodies).
- Embedded languages: PL/pgSQL bodies inside dollar quotes are parsed as PL/pgSQL (separate grammar, v0.8), JSON path expressions are highlighted.
- The v0.1 statement splitter is replaced by the parser's statement boundaries. The splitter's test corpus is kept as regression tests.
- **Test oracle:** CI parses the PostgreSQL regression-test SQL corpus with both `saveslot-sql` and `pg_query` (libpg_query, used only in tests, never shipped) and compares statement boundaries and node kinds. Divergence above a threshold fails the build. `cargo-fuzz` runs the parser continuously; any panic is a release blocker.

**Semantic layer (`saveslot-lang`)**

- **Analysis unit: one statement.** Statements are short, so re-analyzing the statement under the cursor on every keystroke costs well under a millisecond. Script-level facts (temp tables created earlier in the script, `SET search_path`, variables) are collected by a cheap linear pre-pass. This avoids an incremental-computation framework (salsa) for v0.10; revisit only if profiling demands it.
- **Scopes and resolution:** CTEs (including recursive), subqueries, derived tables, `LATERAL`, aliases, `USING`/`NATURAL` joins, correlated references, `search_path` (from the session, overridable per file), and cross-database names on CockroachDB.
- **Types:** column types from the model; literal types; function and operator return types from the model's function catalog (overload resolution simplified to arity plus category matching). Types power completion ranking, inspections, and parameter hints.
- **Output:** a `Analysis` value that the editor queries for completions, hovers, diagnostics, go-to targets, highlights, inlay hints, and code actions. The interface is LSP-shaped on purpose.

**Editor integration.** GPUI Kit's `Editor` must expose completion menus, hover popovers, diagnostics underlines, inlay hints, code actions, multi-cursor, and folding. A v0.4 spike verifies each hook. For any gap the order of preference matches v0.1's policy: contribute upstream, wrap, or build a narrow custom element.

### 6.6 Background task system

Exports, imports, cross-source copies, dumps, restores, full-text search, schema compare, and large introspections all run as **background tasks**:

- `TaskManager` (app global) owns a list of `TaskHandle { id, kind, title, progress: watch::Receiver<Progress>, cancel, result }`.
- A **Background Tasks** tool window lists running and finished tasks with progress, throughput, elapsed time, Cancel, and "Show result".
- The status bar shows a compact indicator. Finished tasks raise a notification with an action (Open file, Show errors, Open table).
- Every task declares which sessions it uses (from the per-profile session pool, design.md §6.4), so a long export never blocks browsing.
- Tasks survive closing the tab that started them, but not app quit. On quit with running tasks, SaveSlot asks.

### 6.7 Local storage

v0.1 keeps history in `history.jsonl`. v0.10 needs indexed search over history, local history of files, persisted object models, and saved result snapshots. These move into one embedded SQLite database:

| Store | Format | Content |
|---|---|---|
| `connections.toml`, `settings.toml`, `keymap.toml`, `code-style.toml` | TOML (human-editable, unchanged role) | Configuration |
| `saveslot.db` | SQLite (WAL, FTS5) | Query history (full-text indexed), local file history, object model cache, pinned result snapshots, task log |
| Workspace `.saveslot/` folder | TOML | Per-project data sources, file ↔ data source mappings, run configurations (§7.13) |

A v0.2 migration imports `history.jsonl` once and keeps it as a backup. The database is versioned with forward-only migrations. Corruption is handled by moving the file aside and starting fresh (everything in it is a cache or history, never configuration).

### 6.8 Networking

`saveslot-net` gives every driver the same transport options:

- **SSH tunnels** with [`russh`](https://crates.io/crates/russh) (pure Rust, no OpenSSH dependency): password, key file (with passphrase in the keychain), SSH agent, jump hosts (`ProxyJump` chains), keep-alive, and **mandatory `known_hosts` verification** (first-use prompt with fingerprint, then strict). `~/.ssh/config` host aliases are read.
- **Proxies:** SOCKS5 and HTTP CONNECT, per data source or from system settings.
- **Cloud auth token providers:** AWS RDS IAM (SigV4-signed token, credentials from the standard AWS chain and profiles), Google Cloud SQL / AlloyDB IAM (ADC), Azure Entra ID. Tokens refresh before expiry; reconnects fetch a fresh token.
- Tunnels are shared across sessions of the same data source and torn down when the last session closes.

### 6.9 UI shell: from workspace to IDE

v0.1's fixed sidebar + tabs layout becomes a docking IDE layout on GPUI Kit's `DockArea`:

```
┌──────────────────────────────────────────────────────────────────────────────────────┐
│ ◆ SaveSlot   prod-crdb ▾ (red)  app ▾  public ▾   Tx: Manual ▾ ⟲ ✓   🔍 Search Everywhere │
├──┬──────────────────────┬──────────────────────────────────────────────┬────────────┤
│▣ │ DATABASE EXPLORER  ⚙ │ [orders.sql ×] [users ×] [console 1 ×]       │ STRUCTURE  │
│📁│ 🔍 filter             │ 1  SELECT o.id, c.name, sum(li.qty)          │ ▾ SELECT   │
│⏱ │ ▾ ● prod-crdb   ⟳     │ 2    FROM orders o                           │   orders o │
│⚙ │   ▾ app               │ 3    JOIN customers c ON c.id = o.cust▏      │   custom.. │
│  │     ▾ public          │        ┌────────────────────────────┐        │            │
│  │       ▾ tables (42)   │        │ customer_id   bigint  FK → │        │ PROBLEMS   │
│  │         ▸ orders      │        │ customer_ref  text         │        │ ⚠ 1 warn   │
│  │         ▸ customers   │        └────────────────────────────┘        │            │
│  │       ▸ views (7)     ├──────────────────────────────────────────────┤            │
│  │       ▸ routines (12) │ Output │ Result 1 📌 │ Plan │ Chart          │            │
│  │   ▸ system            │ ┌─────┬──────────┬─────────┐ Σ sum=1,204    │            │
│  │ ▸ ● local-sqlite      │ │ id  │ name     │ sum     │   avg=12.0     │            │
│  │                       │ ├─────┼──────────┼─────────┤                │            │
│  │ SERVICES              │ │ 101 │ Acme     │ 42      │                │            │
│  │ ▸ console 1 (in tx)   │ └─────┴──────────┴─────────┘                │            │
├──┴──────────────────────┴──────────────────────────────────────────────┴────────────┤
│ ● prod-crdb · CockroachDB v25.x · app_rw · Tx open 12s · 2 tasks ▸ · UTF-8 · Ln 3, Col 38 │
└──────────────────────────────────────────────────────────────────────────────────────┘
```

**Tool windows:** Database Explorer, Files (project), Services (data sources, sessions, consoles, running queries), Structure (outline of the current script), Problems (diagnostics across open files), Find (usages and search results), History, Background Tasks, Bookmarks. Each can dock left, right, or bottom, float, or hide. Layout is saved per workspace.

**Global entry points:**

| Entry point | Shortcut (Linux/Win; Cmd on macOS) | Finds |
|---|---|---|
| Search Everywhere | `Shift Shift` | Everything below, plus settings and actions |
| Go to Object | `Ctrl+N` | Tables, views, routines, any object in any connected data source |
| Go to File | `Ctrl+Shift+N` | Project files, scratches, consoles |
| Go to Symbol | `Ctrl+Alt+Shift+N` | Objects + CTEs, aliases, and named statements in files |
| Find Action | `Ctrl+Shift+A` | Every action, with its shortcut |
| Recent | `Ctrl+E` | Recent files, tabs, objects |

The search index is built from the persisted object model and the workspace file index; it answers in < 50 ms on 50k objects (§9).

## 7. Feature specifications

Each table lists features with an ID, the milestone that ships it, and notes. IDs are referenced from the milestone plans (§12) and from future phase files. **SaveSlot extra** marks capabilities beyond the DataGrip benchmark.

### 7.1 Connectivity and data sources (CN)

| ID | Feature | Milestone | Notes |
|---|---|---|---|
| CN-1 | Data source folders/groups, drag to reorder, per-group color | v0.2 | Folders in the explorer and the connection manager |
| CN-2 | Global vs workspace data sources | v0.9 | Workspace data sources live in `.saveslot/` and can be committed (no secrets) |
| CN-3 | SSH tunnels: password, key, agent, jump hosts, `~/.ssh/config` aliases | v0.12 | §6.8; strict host-key verification. Planned for v0.2, not built then |
| CN-4 | SOCKS5 / HTTP proxy | v0.2 | |
| CN-5 | TLS: all v0.1 modes + client certs + CRL; cert pickers with expiry warnings | v0.2 | Extends design.md §12.3 |
| CN-6 | Auth: password, `.pgpass`, `~/.my.cnf`, environment variables, external command (e.g. `op read …`, `vault kv get …`) | v0.2 | Command output used once, never stored |
| CN-7 | "Ask for password every time" and "remember until restart" modes | v0.2 | |
| CN-8 | Connection URL import/export; import data sources from `pg_service.conf` | v0.2 | |
| CN-9 | Cloud IAM auth: AWS RDS/Aurora, GCP Cloud SQL/AlloyDB, Azure Entra ID | v0.12 | Planned for v0.2, not built then. Phase 22 proposes the clouds' own tools instead of token providers in `saveslot-net` |
| CN-10 | Per-data-source startup script (SQL run on every new session) | v0.2 | e.g. `SET search_path`, `SET role` |
| CN-11 | Keep-alive and automatic disconnect after idle | v0.2 | Configurable per data source |
| CN-12 | Driver/session options: statement timeout, lock timeout, `application_name`, arbitrary session parameters | v0.2 | |
| CN-13 | Schema/database visibility patterns ("show only `public`, `app_*`") | v0.3 | Drives introspection scope |
| CN-14 | Introspection level per schema (§6.4) | v0.3 | |
| CN-15 | Import data sources from DBeaver, DataGrip and Beekeeper Studio | v0.10 | One-way import; passwords not imported |
| CN-16 | Kerberos / GSSAPI | After v0.10 | `tokio-postgres` lacks GSSAPI; needs upstream work |
| CN-17 | Production guard rails per environment tag: confirm unbounded DML, DDL, and `TRUNCATE`; optional "dry run in transaction then roll back" | v0.4 | **SaveSlot extra**; needs the parser |

### 7.2 Sessions and transactions (TX)

| ID | Feature | Milestone | Notes |
|---|---|---|---|
| TX-1 | Transaction mode per console: Auto-commit, Manual, Smart (auto until a DML/DDL statement, then manual) | v0.2 | Toolbar toggle; Smart is the default for production-tagged sources |
| TX-2 | Isolation level selector per console | v0.2 | Only levels the engine supports (CockroachDB: SERIALIZABLE, READ COMMITTED) |
| TX-3 | Pending transaction indicator with duration, statement count, Commit/Rollback | v0.2 | Status bar + console tab badge |
| TX-4 | Session management: list sessions per data source, attach a console or file to an existing session, share one session across files | v0.2 | Services tool window |
| TX-5 | Savepoints from the toolbar (create, roll back to) | v0.2 | Capability-gated |
| TX-6 | Idle-in-transaction warning after N minutes | v0.2 | **SaveSlot extra** |
| TX-7 | Read-only enforcement for every engine (session-level where the engine supports it, plus a parser-level block on writes) | v0.3 | MySQL: `SET SESSION TRANSACTION READ ONLY`; SQLite: `SQLITE_OPEN_READONLY` |

### 7.3 Database Explorer and object model (EX)

| ID | Feature | Milestone | Notes |
|---|---|---|---|
| EX-1 | Every object kind in §6.4, grouped by kind, with counts | v0.3 | |
| EX-2 | Persisted model; instant startup; offline browsing | v0.3 | §6.4 |
| EX-3 | Object source/DDL view for every object kind, read-only editor with highlighting | v0.3 | |
| EX-4 | Quick documentation popup (`Ctrl+Q`): columns, types, comments, keys, row estimate, size | v0.3 | Also on hover in the editor |
| EX-5 | Explorer filter, "show only non-empty", "show system objects", sort by name/kind | v0.3 | |
| EX-6 | Dependencies view: "depends on" / "used by" tree for any object | v0.3 | **SaveSlot extra** (graph view); from model edges |
| EX-7 | Table statistics panel: size on disk, indexes size, toast, live/dead tuples, last vacuum/analyze (PG); range count and replicas (CRDB) | v0.3 | |
| EX-8 | Comments: view and edit `COMMENT ON` from the explorer | v0.3 | |
| EX-9 | Favorites / pinned objects per workspace | v0.3 | |
| EX-10 | Copy reference (qualified name), copy DDL, open in new console with `SELECT` | v0.3 | |
| EX-11 | Multiple databases per data source in one tree (all databases on a PostgreSQL server, opt-in) | v0.3 | One metadata session per opened database |
| EX-12 | CockroachDB: regions, zone configs, jobs, changefeeds, ranges per table | v0.3 | **SaveSlot extra** |

### 7.4 Navigation and search (NAV)

| ID | Feature | Milestone | Notes |
|---|---|---|---|
| NAV-1 | Search Everywhere, Go to Object/File/Symbol/Action, Recent (§6.9) | v0.3 | Files and symbols join in v0.9 |
| NAV-2 | Go to declaration from SQL (`Ctrl+B`/`Ctrl+Click`): alias → definition, table → explorer/DDL, column → its table | v0.4 | |
| NAV-3 | Find usages of a database object in project files, consoles, and routine/view sources | v0.8 | Model + workspace index |
| NAV-4 | Full-text search in data: find a value across selected tables/columns | v0.6 | Background task; per-engine search strategy (`ILIKE`, `to_tsvector`, or casts) with a column type filter |
| NAV-5 | Search in object sources (view/routine bodies) | v0.3 | FTS over the persisted model |
| NAV-6 | Bookmarks in files and on objects | v0.9 | |
| NAV-7 | Navigate back/forward across files, tabs, and objects | v0.3 | |

### 7.5 SQL editor and language intelligence (ED)

| ID | Feature | Milestone | Notes |
|---|---|---|---|
| ED-1 | Resilient dialect-aware parsing and semantic highlighting (tables, columns, aliases, functions, parameters colored distinctly) | v0.4 | §6.5 |
| ED-2 | Schema-aware completion: objects, columns in scope, aliases, CTE columns, functions with signatures, keywords by position | v0.4 | Ranked by type and usage frequency |
| ED-3 | Join completion from foreign keys (`JOIN customers c ON ` → `c.id = o.customer_id`) | v0.4 | Virtual FKs (SC-6) included in v0.7 |
| ED-4 | `*` expansion; INSERT column/value list completion; `GROUP BY` completion from non-aggregated select items | v0.4 | |
| ED-5 | Parameter info (function signatures) and inlay hints (column names in `INSERT … VALUES`) | v0.4 | |
| ED-6 | Formatter with a configurable code style: keyword case, identifier case, indent, comma position, alignment, line width, per-clause wrapping | v0.4 | `code-style.toml`, shareable per workspace |
| ED-7 | Query parameters: `:name`, `$1`, `?`, `${var}` patterns; prompt with type and history; per-file saved values | v0.4 | Patterns configurable |
| ED-8 | Diagnostics, part 1: syntax errors, unresolved object/column, ambiguous column | v0.4 | |
| ED-9 | Diagnostics, part 2 (inspections), each with severity and on/off settings: `UPDATE`/`DELETE` without `WHERE`; type mismatch in comparisons; `NOT IN` with nullable subquery; unused CTE/alias; redundant `ORDER BY` in subquery; implicit cross join; missing column in `GROUP BY`; non-sargable predicate on indexed column; `SELECT *` in view definitions; deprecated syntax per server version | v0.8 | |
| ED-10 | Quick fixes (`Alt+Enter`): qualify name, add alias, add missing `GROUP BY` column, wrap in transaction, add `WHERE` stub, create missing table/column (generates DDL) | v0.8 | |
| ED-11 | Refactorings: rename alias/CTE/parameter in file; rename database object (generates `ALTER … RENAME` and updates references in open files and project, with preview); introduce alias; extract CTE; inline CTE; expand/collapse `*` | v0.8 | Object rename always previews SQL |
| ED-12 | Live templates (`sel`, `ins`, `upd`, `cte`, …) with variables; user-defined templates | v0.8 | |
| ED-13 | Postfix completion (`users.sel` → `SELECT * FROM users`) | v0.8 | |
| ED-14 | Multi-cursor, column selection, code folding (statements, CTEs, dollar-quoted bodies), structure outline | v0.4 | Depends on GPUI Kit `Editor` spike |
| ED-15 | Context-aware statement selection (`Ctrl+W` extend selection by syntax node) | v0.4 | CST-based |
| ED-16 | Execute the statement under caret with smart detection (no explicit `;` needed), or the selection, or the whole file; choose target data source/schema per file | v0.4 | Replaces v0.1 splitter UX |
| ED-17 | PL/pgSQL body parsing: highlighting, completion of variables and parameters, unresolved-reference diagnostics inside functions | v0.8 | Separate grammar |
| ED-18 | Comment/uncomment, duplicate line, move statement up/down, case conversion, join lines | v0.4 | |
| ED-19 | Language injection: JSON/JSONPath in string literals with highlighting and validation | v0.8 | |

### 7.6 Query execution and results (RUN)

| ID | Feature | Milestone | Notes |
|---|---|---|---|
| RUN-1 | Consoles per data source (unsaved, auto-persisted) and SQL files attached to a data source | v0.4 | Files formalized in v0.9 |
| RUN-2 | Result tabs per statement; pin a result tab so the next run opens a new one | v0.4 | |
| RUN-3 | Output tool window: executed statements with timing, row counts, notices, errors, warnings, with click-to-source | v0.4 | Replaces v0.1 Messages tab |
| RUN-4 | Results in editor (inline result under the statement) as an option | v0.8 | |
| RUN-5 | Compare two result sets (row diff by key or by position) | v0.5 | |
| RUN-6 | Query history: searchable (FTS), filter by data source/outcome/date, re-run, open in console | v0.2 | §6.7 |
| RUN-7 | Run SQL file against a data source without opening it (streamed, for large scripts) with progress and error policy | v0.6 | Background task |
| RUN-8 | Execution limits: max rows, statement timeout, fetch size per console | v0.2 | Extends design.md §8.2 |
| RUN-9 | Run configurations: named "file + data source + parameters" presets, runnable from Search Everywhere | v0.10 | |
| RUN-10 | Query profiling: `EXPLAIN ANALYZE` run in a rolled-back transaction for DML, so analyzing an `UPDATE` never changes data | v0.8 | **SaveSlot extra** safety default |

### 7.7 Data editor (GR)

| ID | Feature | Milestone | Notes |
|---|---|---|---|
| GR-1 | Keyset pagination for tables with a usable key; OFFSET only as a fallback | v0.5 | Planned in design.md §9.1 |
| GR-2 | Local (client-side) sort and filter over loaded rows, alongside server-side sort and filter | v0.5 | Needs typed values (§6.3) |
| GR-3 | Filter by value from the context menu (`= value`, `<> value`, `IS NULL`, `LIKE`, ranges); filter bar completion via the language engine | v0.5 | |
| GR-4 | Foreign-key navigation: go to referenced row, show referencing rows (opens filtered tab or a split detail grid) | v0.5 | |
| GR-5 | Aggregate view for the selection: count, distinct count, sum, avg, min, max, median, with types | v0.5 | |
| GR-6 | Transposed view (rows as columns) and record view (one row as a form) | v0.5 | |
| GR-7 | Text view (aligned plain text) and tree view (JSON/hierarchical) of a result | v0.5 | |
| GR-8 | Value editors: JSON/JSONB (pretty, validate), XML, long text, binary (hex + image preview), arrays (element list), date/time pickers, enum dropdowns, boolean toggles | v0.5 | Extends design.md §10.4 |
| GR-9 | Bulk edit: set a value/NULL/DEFAULT for all selected cells; fill down; clone row; paste TSV/CSV from clipboard as inserts or updates | v0.5 | Still buffered and previewed |
| GR-10 | Submit modes: manual (v0.1), auto-submit per row (opt-in, never default on production tags) | v0.5 | |
| GR-11 | Column management: hide, reorder, freeze, per-table saved layouts, show comments and types in headers | v0.5 | |
| GR-12 | Number/date/time display formats, timezone display, binary display mode, configurable NULL text | v0.5 | Display only; stored text unchanged |
| GR-13 | Copy as: TSV, CSV, Markdown, JSON, SQL `INSERT`/`UPDATE`, `WHERE` clause, `IN (…)` list; any extractor (IO-2) | v0.5 | |
| GR-14 | Find in results (`Ctrl+F` within the grid), highlight matches | v0.5 | |
| GR-15 | Editable query results when the query maps to a single table with a row identity | v0.5 | Origin from `table_oid`/`column_id` (design.md §7.2) |
| GR-16 | Generated test data for a table: per-column generators (sequence, random in range, from list, faker-style names/emails, FK-aware sampling) | v0.6 | **SaveSlot extra** |

### 7.8 Visualization (VZ)

| ID | Feature | Milestone | Notes |
|---|---|---|---|
| VZ-1 | Result charts: line, bar, area, scatter, pie; series and axis selection; aggregation; export PNG/SVG | v0.5 | GPUI Kit chart components, verified by spike; fallback is a GPUI canvas element |
| VZ-2 | Geo viewer for PostGIS/geometry columns on a map tile layer (tile server configurable, off by default) or plain coordinate plot (default, no network) | v0.5 | Privacy: no tiles fetched unless enabled |
| VZ-3 | Visual explain: plan tree with per-node cost, rows (estimated vs actual), time, loops, buffers; hot-node highlighting; plan as diagram and as flame graph | v0.8 | PG `FORMAT JSON`; CRDB `EXPLAIN (VERBOSE)` / `EXPLAIN ANALYZE`; MySQL `FORMAT=JSON` |
| VZ-4 | Plan comparison: diff two plans of the same query (before/after an index) | v0.8 | **SaveSlot extra** |
| VZ-5 | Plan advice: flag seq scans on large tables, row-estimate misses > 10×, sorts spilling to disk, nested loops over large inputs | v0.8 | **SaveSlot extra** |
| VZ-6 | CockroachDB DistSQL plan diagram | v0.8 | **SaveSlot extra** |

### 7.9 Schema tooling (SC)

| ID | Feature | Milestone | Notes |
|---|---|---|---|
| SC-1 | Create/modify table dialog: columns, types (with completion), defaults, nullability, identity/generated, keys, FKs, checks, indexes, comments, partitioning, with a live DDL preview | v0.7 | Model edit → diff → DDL (§6.4) |
| SC-2 | Create/modify dialogs for view, materialized view, index, sequence, schema, function/procedure (source editor), trigger, type/enum/domain, extension, role | v0.7 | |
| SC-3 | Drop with dependency preview (`CASCADE` effects listed before running) | v0.7 | |
| SC-4 | Every schema change runs as previewed SQL in a transaction where the engine supports transactional DDL; non-transactional engines warn | v0.7 | Safety rule |
| SC-5 | SQL generator: DDL for any selection of objects, with options (include drops, `IF NOT EXISTS`, owners, grants, comments), ordered by dependencies | v0.7 | |
| SC-6 | Virtual foreign keys and virtual columns: declared locally per data source, used by FK navigation, completion, and diagrams | v0.7 | Stored in workspace `.saveslot/` |
| SC-7 | Schema compare: data source ↔ data source, schema ↔ schema, data source ↔ DDL files; side-by-side tree with per-object diff | v0.7 | Diff engine §6.4 |
| SC-8 | Migration script generation from a comparison, with per-change opt-in and destructive changes flagged | v0.7 | Never auto-run; opens in a console for review |
| SC-9 | ER diagrams: from selected objects or a whole schema; auto-layout; manual arrange saved per workspace; show columns/keys only/names only; FK and virtual FK edges | v0.7 | `saveslot-diagram` + GPUI canvas element |
| SC-10 | Diagram export: SVG, PNG, Mermaid, PlantUML, DBML | v0.7 | |
| SC-11 | DDL data source: a folder of `.sql` files treated as a data source (browse, complete against, compare with a live database) | v0.10 | Parses DDL into the model |
| SC-12 | Table copy-structure: create a table like another, across schemas or data sources (with type mapping) | v0.6 | Uses IO type mapping |

### 7.10 Import, export, and data movement (IO)

| ID | Feature | Milestone | Notes |
|---|---|---|---|
| IO-1 | Export formats: CSV, TSV, JSON (array and lines), XML, HTML table, Markdown, Excel (`.xlsx`), SQL `INSERT`, SQL `UPDATE`, SQL `MERGE`/`UPSERT`, Parquet | v0.6 | Streaming; `rust_xlsxwriter`, `arrow`/`parquet` crates |
| IO-2 | User extractors: templates (MiniJinja) with access to columns, rows, types, and helpers; shipped examples; usable from Copy as and Export | v0.6 | Replaces DataGrip's Groovy/JS extractors with a sandboxed template language |
| IO-3 | Export of a table, a query, or a whole schema (one file per table), with compression (gzip/zstd) | v0.6 | Background task |
| IO-4 | Import wizard: CSV/TSV/JSON lines/Excel/Parquet → new or existing table; header detection; encoding and delimiter sniffing; column mapping; type inference with override; preview of first N rows; error policy (stop / skip and log / write rejects file) | v0.6 | `calamine` for Excel |
| IO-5 | Fast load path: `COPY FROM STDIN` on PostgreSQL/CockroachDB; batched multi-row `INSERT` elsewhere; configurable batch size and commit interval | v0.6 | |
| IO-6 | Cross-source copy: drag a table (or query result) onto another data source/schema; create target table with mapped types or append to an existing one; streaming with progress | v0.6 | `TypeMapper` per dialect pair |
| IO-7 | Dump and restore through native tools: `pg_dump`/`pg_restore`/`psql`, `mysqldump`/`mysql`; SQLite backup API; tool path detection, version matching against the server, full option UI, live log | v0.6 | Tools are not bundled; SaveSlot locates them and warns on version mismatch |
| IO-8 | CockroachDB `BACKUP`/`RESTORE`/`EXPORT`/`IMPORT INTO` job UI with job progress from `SHOW JOBS` | v0.8 | **SaveSlot extra** |
| IO-9 | Export DDL (SC-5) and data together as a reproducible script | v0.7 | |

### 7.11 Administration and monitoring (AD)

| ID | Feature | Milestone | Notes |
|---|---|---|---|
| AD-1 | Roles and users in the explorer: attributes, memberships, effective privileges | v0.8 | |
| AD-2 | Grants editor: object privileges matrix (role × privilege) with SQL preview; default privileges | v0.8 | |
| AD-3 | Server activity: sessions with state, query, wait events, duration, client; cancel query / terminate session with confirmation | v0.8 | **SaveSlot extra**; PG `pg_stat_activity`, CRDB `SHOW SESSIONS`/`SHOW QUERIES`, MySQL `processlist` |
| AD-4 | Locks view with blocking chains | v0.8 | **SaveSlot extra** |
| AD-5 | Server settings browser (`pg_settings`, cluster settings), with "changed from default" filter | v0.8 | **SaveSlot extra** |
| AD-6 | Top statements from `pg_stat_statements` / CRDB statement statistics when available, with click-to-explain | v0.8 | **SaveSlot extra** |
| AD-7 | Maintenance actions with preview: `VACUUM`, `ANALYZE`, `REINDEX`, `REFRESH MATERIALIZED VIEW`, CRDB `ALTER TABLE … SPLIT/SCATTER` | v0.8 | |
| AD-8 | Live server overview: connections, throughput, lock waits, longest statement and more over time, with a way to the cause | v0.12 | **SaveSlot extra**; read only while the overview is open |

### 7.12 Routine development and debugging (DBG)

| ID | Feature | Milestone | Notes |
|---|---|---|---|
| DBG-1 | Record a run of a PL/pgSQL function, procedure or trigger function and replay it: breakpoints, step in/over/out/back, variables, call stack | v0.10 | PostgreSQL. No extension on the server; the run is undone (ADR-106). No live pause |
| DBG-2 | Routine editor: edit source, compile (`CREATE OR REPLACE`) with diagnostics mapped to lines, run with parameter prompt | v0.7 | |
| DBG-3 | Trigger and rule source editing with the same flow | v0.7 | |

### 7.13 Workspace, files, and history (WS)

| ID | Feature | Milestone | Notes |
|---|---|---|---|
| WS-1 | Workspaces (projects): a folder with `.saveslot/` holding data sources, mappings, layouts, run configurations | v0.9 | Open folder = open workspace |
| WS-2 | Files tool window: attached folders, create/rename/move SQL files, file ↔ data source/schema mapping | v0.9 | |
| WS-3 | Scratch files (any language: SQL, JSON, Markdown, CSV) outside the workspace | v0.9 | |
| WS-4 | Local history: automatic snapshots of every file and console on save/run; diff and restore | v0.9 | §6.7 |
| WS-5 | Git status: file colors in the tree, gutter change markers, diff against `HEAD` | v0.9 | Read-only via `gix`; no commit UI (§3.2) |
| WS-6 | Diff viewer: files, DDL, results, plans | v0.7 | Shared component used by SC-7, VZ-4, RUN-5 |
| WS-7 | Session restore: reopen tabs, consoles, layouts, and unsaved console text after restart or crash | v0.2 | |
| WS-8 | Integrated terminal tool window | After v0.10 | GPUI Kit has no terminal component; low value vs. effort |

### 7.14 AI assistant (AI)

**Parked, not scheduled.** The owner decided not to add AI yet; nothing here is part of v0.10, and the plan is kept in [Parked: AI assistant](phases/later/ai-assistant.md). When scheduled: off by default, and each item below works only after the user enables AI, picks a provider, and grants per-data-source consent.

| ID | Feature | Milestone | Notes |
|---|---|---|---|
| AI-1 | Providers: Anthropic, any OpenAI-compatible endpoint, local models (Ollama / llama.cpp server) | Not scheduled | Keys in the keychain |
| AI-2 | Consent model: per data source, choose what may be sent: nothing, object names, structure (names + types + keys), structure + comments. **Row data is never sent** unless the user attaches a result explicitly | Not scheduled | Enforced in `saveslot-ai` by a filter over the model, not by prompt wording |
| AI-3 | Natural language → SQL in the editor, validated by the language engine before insertion (unresolved references flagged) | Not scheduled | |
| AI-4 | Explain query, explain plan, explain error (with fix proposal as a diff) | Not scheduled | |
| AI-5 | Generate DDL, comments, and test-data rules from a description | Not scheduled | |
| AI-6 | Audit log of every AI request (provider, size, which objects' metadata were included) in local history | Not scheduled | **SaveSlot extra** |

### 7.15 Customization and extensibility (CU)

| ID | Feature | Milestone | Notes |
|---|---|---|---|
| CU-1 | Settings UI with search, covering every setting in `settings.toml` | v0.2 | |
| CU-2 | Keymaps: SaveSlot default, IntelliJ/DataGrip-style, VS Code-style; user overrides; conflict detection | v0.10 | Action names are a stable API from v0.10 |
| CU-3 | Themes: light/dark/high-contrast built in; user themes (GPUI Kit theme JSON); follow OS appearance | v0.10 | |
| CU-4 | Editor fonts, ligatures, line height, UI scale | v0.2 | |
| CU-5 | External tools: run a configured program with placeholders (`$FILE`, `$FILE_DIR`, `$SELECTION`, `$DATASOURCE_HOST`, `$DATASOURCE_PORT`, `$DATASOURCE_DB`, `$DATASOURCE_USER`; never the password) | v0.10 | |
| CU-6 | Settings export/import (single file, secrets excluded) | v0.10 | |
| CU-7 | Code style, inspection profiles, live templates, extractors stored per user or per workspace | v0.8 | |
| CU-8 | WASM plugin API | After v0.10 | §14 |

## 8. Security, privacy, and safety

v0.1's rules (design.md §12) all stand. v0.10 adds:

- **Secrets:** SSH passphrases, and cloud credentials (when not using the standard credential chains) go in the OS keychain under the same scheme. Workspace files (`.saveslot/`) are designed to be committed, so they never contain secrets; a check at write time refuses anything that looks like a credential.
- **SSH:** strict host-key checking with a first-use prompt; agent forwarding is never enabled; tunnels bind to `127.0.0.1` on a random port.
- **Production guard rails (CN-17):** on data sources tagged as production, the parser classifies each statement before it runs. Unbounded `UPDATE`/`DELETE`, any DDL, `TRUNCATE`, and `DROP` require confirmation showing the statement and the target data source. The rule set is configurable but on by default. If the parser cannot classify a statement (opaque node), it is treated as a write.
- **Read-only (TX-7):** enforced in the session *and* by the parser. Either layer alone blocks writes.
- **Extractor templates** run in MiniJinja's sandbox: no file system, network, or process access.
- **External tools and dump/restore** run commands the user configured. Passwords are passed through environment variables (`PGPASSWORD`, `MYSQL_PWD`) or temporary `0600` pass files deleted afterward, never on the command line where other users could see them in the process list.
- **Network calls inventory:** a settings page lists every outbound non-database network feature (update check, map tiles) with its on/off state. All are off by default except the update check, which asks on first run.
- **Telemetry:** none. Crash reports stay local; the crash dialog offers to open a pre-filled GitHub issue with the report attached by the user.
- **Supply chain:** `cargo-deny` (licenses, advisories, duplicate versions) and `cargo-vet` or `cargo-audit` in CI; release builds are reproducible from the tag; SBOM published with each release.

## 9. Performance budgets for v0.10

v0.1 budgets (design.md §14) stay. New ones:

| Metric | Budget |
|---|---|
| Completion popup after keystroke (model with 10k tables, 200k columns) | < 50 ms p95 |
| Diagnostics refresh after an edit (current statement) | < 30 ms p95 |
| Format a 2,000-line script | < 200 ms |
| Parse a 50k-line migration file | < 1 s, < 200 MB |
| Search Everywhere results (50k objects + 5k files) | < 50 ms per keystroke |
| Startup to usable explorer from persisted model (10k objects) | < 1 s |
| Full introspection, 10k tables (Level 2) on LAN | < 30 s, in the background, UI responsive |
| ER diagram: layout of 200 tables | < 2 s; pan/zoom at 60 fps |
| Import CSV via `COPY`, 10M rows | at most 3 times as long as `psql \copy`, constant memory (changed 2026-12-28, see [perf/v0.10.md](perf/v0.10.md#the-budget-that-changed)) |
| Cross-source copy, 10M rows | constant memory |
| Visual explain render, 500-node plan | < 300 ms |
| Idle memory with 3 data sources, 20 tabs | < 500 MB |

The numbers of v0.10 are in [perf/v0.10.md](perf/v0.10.md).

Budgets are checked by a benchmark suite (`criterion` for engine code, scripted GPUI scenarios for UI) that runs on every release candidate on reference hardware; regressions > 10% block the release.

## 10. Quality and testing strategy

Extends design.md §15:

| Level | What | Notes |
|---|---|---|
| Parser corpus | PostgreSQL regression SQL, CockroachDB logic-test SQL, SQLite test SQL, MySQL test suite SQL; compared to `pg_query` for PostgreSQL | Thresholds per dialect; tracked over time |
| Fuzzing | Parser, lexer, formatter (idempotence: `fmt(fmt(x)) == fmt(x)`; semantics: token stream preserved), URL and config parsers | `cargo-fuzz` weekly in CI; crash = release blocker |
| Property tests | Edit planner, diff engine (`apply(diff(a,b), a) == b` against a real database), type mapper round-trips | `proptest` |
| Language snapshots | Completion lists, diagnostics, and refactoring outputs for fixture scripts | `insta` |
| Driver conformance | One shared behavioral suite run against every engine and version in the matrix (§6.2) | Gate for "supported" |
| Compatibility matrix | PostgreSQL 15–19 (all supported majors at release), CockroachDB latest two versions, SQLite (bundled), MySQL 8.0, 8.4 and 9, MariaDB 10.11, 11.8 and 12.3; managed services are not covered | Matrix pinned at RC time |
| UI scenarios | GPUI test harness: scripted workflows for every milestone's acceptance criteria | |
| Soak | Two-hour scripted session: open/close tabs, run queries, edit, export; memory and handle growth must be flat | Before each RC |
| Accessibility | Keyboard-only walkthrough of every workflow; screen reader pass on each OS | v0.10 RC gate |
| Manual release checklist | Per OS, per engine | |

## 11. Release engineering and distribution

### 11.1 Versioning

- SaveSlot stays at **0.x** (beta) for as long as the project owner wishes. No 1.x version is planned; there is a 1.0 only when the owner explicitly decides so (ADR-046).
- `0.N.0` per milestone, with `0.N.0-beta.K` pre-releases. Minor versions before v0.10 may change config formats, always with an automatic migration and a backup of the old file.
- `0.10.0` after the feature freeze, without release candidates (owner, 2026-12-29), when the exit criteria (§12, v0.10) hold and no release blocker is open.

### 11.2 Signing and updates

Moved out of v0.10 ([phase 18](phases/v0.10/phase-18-release.md#moved-to-later)); signing comes first, because the others build on it. v0.10 ships unsigned: a zip for macOS and Windows, a tarball and a `.deb` for Linux. The aim stays:

- **macOS:** Developer ID signed and notarized, universal binary, DMG.
- **Windows:** Authenticode-signed MSI and portable ZIP (via a code-signing service for open-source projects or a purchased certificate; decision in v0.9).
- **Linux:** tarball, `.deb`, `.rpm`, AppImage, Flatpak (Flathub).
- **Auto-update:** checks a static release manifest; downloads are verified with an Ed25519 signature (key held offline) in addition to platform signing; the user is asked before installing; package-manager installs defer to the package manager.

### 11.3 Channels

Stable only in v0.10. Later: Stable and Preview (nightly from `main`). Preview uses a separate config directory so a broken nightly cannot damage stable settings.

### 11.4 Stability promises from v0.10

- `connections.toml`, `settings.toml`, `keymap.toml`, `code-style.toml`, and workspace `.saveslot/` files: versioned; from v0.10 on, every later version reads every earlier format.
- Action names (used in keymaps): never removed after v0.10; renamed only with an alias.
- Extractor template context (variable names and helper functions): additive only after v0.10.
- Command-line flags (`--verbose`, `--perf`): additive only ([ADR-107](decisions/ADR-107-what-stays-stable.md)).

### 11.5 Documentation

v0.10 keeps its pages on GitHub, with the migration guide. In v0.11, a website with a landing page and the docs in mdBook ([design](superpowers/specs/2026-12-28-website-design.md)). It starts with the user pages as they are; later it gains: getting started per engine, feature guides by area (matching §7), keyboard reference generated from the keymap, extractor template reference, security model, and a "coming from DataGrip/DBeaver/pgAdmin" migration guide.

## 12. Milestones

Sizes are relative (S < M < L < XL), as in the v0.1 plan, not time estimates. Each milestone has a phase file with the work breakdown, spikes, acceptance criteria, and risks:

| Milestone | Phase file |
|---|---|
| v0.2 | [Phase 9: Connected](phases/v0.2/phase-9-connected.md) |
| v0.3 | [Phase 10: Object model](phases/v0.3/phase-10-object-model.md) |
| v0.4 | [Phase 11: Language engine](phases/v0.4/phase-11-language-engine.md) |
| v0.5 | [Phase 12: Grid Pro](phases/v0.5/phase-12-grid-pro.md) |
| v0.6 | [Phase 13: Data movement](phases/v0.6/phase-13-data-movement.md) |
| v0.7 | [Phase 14: Schema tooling](phases/v0.7/phase-14-schema-tooling.md) |
| v0.8 | [Phase 15: Insight](phases/v0.8/phase-15-insight.md) |
| v0.9 | [Phase 16: MySQL and MariaDB](phases/v0.9/phase-16-mysql-mariadb.md) + [Phase 17: Workspace](phases/v0.9/phase-17-workspace.md) |
| v0.10 | [Phase 17f–17l](phases/v0.10/phase-18-release.md#before-the-freeze-phase-17f17l) (moved from v0.9) + [Phase 18: v0.10 release](phases/v0.10/phase-18-release.md) |

### v0.2 "Connected": connectivity, sessions, shell (L)

- **Scope:** CN-1, 3–12 (CN-3 and CN-9 were not built and moved to v0.12, §14.2); TX-1–6; RUN-6, RUN-8; WS-7; CU-1, CU-4. Background task system (§6.6). Local SQLite store and history migration (§6.7). `DockArea` shell with tool windows (§6.9) and Fluent string externalization.
- **Exit criteria:** connect through a two-hop SSH jump host and an AWS RDS IAM token; Smart commit mode works on PG and CRDB; a long export runs in Background Tasks while the user keeps browsing; restart restores every tab and unsaved console.

### v0.3 "Model": object model, explorer, second engine (XL)

- **Scope:** §6.2 capabilities and conformance suite; SQLite driver; §6.4 model, levels, persistence, fingerprints; EX-1–12; CN-13, CN-14; NAV-1 (objects), NAV-5, NAV-7; TX-7.
- **Exit criteria:** a 10k-table PostgreSQL catalog introspects in the background within budget and browses instantly after restart; SQLite passes the conformance suite with no UI code branching on engine kind; dependencies view correct on the fixture schema.

### v0.4 "Language": SQL engine I (XL)

- **Scope:** §6.5 parser and semantic layer for PG, CRDB, SQLite; ED-1–8, 14–16, 18; NAV-2; RUN-1–3; CN-17 guard rails.
- **Spikes first:** GPUI Kit `Editor` hooks (completion, hover, diagnostics, inlay hints, code actions, multi-cursor, folding).
- **Exit criteria:** parser corpus thresholds met (≥ 99% statement-boundary agreement with `pg_query` on the PG regression corpus); completion within budget on the 10k-table fixture; formatter idempotent under fuzzing; guard rails block an unbounded `DELETE` on a production-tagged source.

### v0.5 "Grid Pro": data editor and typed values (L)

- **Scope:** §6.3 typed values; GR-1–15; VZ-1, VZ-2; RUN-5.
- **Exit criteria:** FK navigation both directions on the fixture schema; aggregates match server-computed results on every numeric type; keyset paging scrolls a 50M-row table without OFFSET slowdown; charts render 100k points at 60 fps.

### v0.6 "Move": import, export, data movement (L)

- **Scope:** IO-1–7; GR-16; NAV-4; RUN-7; SC-12.
- **Exit criteria:** round-trip test for every export format that has an importer (export → import → compare = identical); copy 10M rows PG → SQLite and SQLite → CRDB at constant memory; `pg_dump` version mismatch detected and explained.

### v0.7 "Schema": schema tooling (XL)

- **Scope:** diff engine (§6.4); SC-1–10; DBG-2, DBG-3; IO-9; WS-6.
- **Exit criteria:** property test `apply(diff(a, b), a) == b` passes against live PG and CRDB for generated schema pairs; ER diagram of 200 tables within budget; every modify dialog's DDL preview matches what actually runs.

### v0.8 "Insight": language engine II, performance, admin (XL)

- **Scope:** ED-9–13, 17, 19; NAV-3; RUN-4, RUN-10; VZ-3–6; AD-1–7; IO-8; CU-7.
- **Exit criteria:** every inspection has positive and negative snapshot tests; object rename refactoring updates references across a 500-file fixture project with a correct preview; visual explain renders plans from all supported engines; `EXPLAIN ANALYZE` on DML provably leaves data unchanged.

### v0.9 "Workspace": more engines, workspace, customization (XL)

- **Scope:** MySQL/MariaDB driver and dialects (to Tier 2 per §4); WS-1–5; CN-2; NAV-1 (files, symbols), NAV-6. The rest of Phase 17 (SC-11, CN-15, RUN-9, CU-2, 3, 5, 6, DBG-1) moved to v0.10.
- **Exit criteria:** MySQL 8.4 and MariaDB LTS pass the conformance suite and the language corpus thresholds; a workspace with committed `.saveslot/` opens on another machine with only passwords missing.

### v0.10 "Release": the rest of Phase 17, then hardening (L)

- **Scope:** first what v0.9 left (Phase 17f–17l): SC-11, CN-15, RUN-9, CU-2, 3, 5, 6; DBG-1. Then feature freeze. Bug fixing, performance budget sign-off (§9), security review, stability promises (§11.4) frozen. Signing, automatic updates, package managers and a docs site moved to a later version.
- **Exit criteria:** DataGrip keymap covers every SaveSlot action that has a DataGrip equivalent; all milestones' acceptance criteria green on the full compatibility matrix; zero open release blockers; benchmark suite within budgets; one RC without new blockers; soak test flat.

```mermaid
flowchart LR
    B[v0.1 beta] --> M2[v0.2 Connected]
    M2 --> M3[v0.3 Model + SQLite]
    M3 --> M4[v0.4 Language I]
    M3 --> M5[v0.5 Grid Pro]
    M4 --> M5
    M5 --> M6[v0.6 Move]
    M4 --> M7[v0.7 Schema]
    M6 --> M7
    M7 --> M8[v0.8 Insight]
    M4 --> M9a[MySQL/MariaDB driver work]
    M8 --> M9[v0.9 Workspace]
    M9a --> M9
    M9 --> R[v0.10 Release]
```

The MySQL/MariaDB driver and dialect can start in parallel once the language engine's dialect interfaces exist (after v0.4), and land in v0.9. Typed values (start of v0.5) and the diff engine (start of v0.7) are the critical-path enablers inside their milestones.

## 13. Risks and open questions

| # | Risk / question | Impact | Mitigation / decision point |
|---|---|---|---|
| V1 | **Language engine scope.** A DataGrip-class SQL engine is years of work at JetBrains | v0.4/v0.8 slip, or a shallow engine | Staged grammar coverage with opaque-statement fallback (§6.5); corpus thresholds make progress measurable; statement-granular analysis keeps the design simple |
| V2 | GPUI Kit `Editor` lacks IDE hooks (completion UI, inlay hints, code actions) | Blocks ED features | v0.4 spike before engine work; upstream contributions budgeted; fallback is a SaveSlot-owned editor element built on GPUI Kit's text primitives |
| V3 | Abstractions leak when engines 3–5 arrive | Rework of model and UI | SQLite as the second engine early (v0.3); capability gating; conformance suite |
| V4 | Typed-value layer causes lossy edits | Data corruption | Text stays the source of truth for writes (§6.3); property tests on round-trip per type |
| V5 | Diff engine generates destructive or wrong migrations | Data loss | Never auto-run; destructive changes flagged and opt-in; live-database property tests (v0.7 exit criteria) |
| V6 | Scope creep: 150+ features | v0.10 never ships | Milestone exit criteria are the contract; features without an exit-criteria owner move to after v0.10; DBG-1 was marked as slippable from the start |
| V7 | ER diagram canvas performance in GPUI | Poor UX on large schemas | Custom GPUI element with viewport culling; layout off the UI thread |
| V8 | Windows signing cost/eligibility | Unsigned Windows v0.10 | Decide in v0.9; fallback is a signed MSI via an open-source signing program |
| V9 | `tokio-postgres` gaps (GSSAPI, some COPY variants on CRDB) | Missing auth or slow import | GSSAPI after v0.10 (CN-16); COPY fallback to batched INSERT |
| V10 | AI features erode the privacy story | Trust | AI is parked (§7.14). If scheduled: off by default, consent enforced in code, audit log, local-model option |
| Q1 | MySQL driver crate: `mysql_async` vs `sqlx` | Driver effort | Decide in a spike after v0.4; criteria: text protocol access, cancel, streaming, TLS via rustls |
| Q2 | Persisted model format: postcard blobs vs normalized SQLite tables | Search and incremental update speed | Prototype both in v0.3 against the 10k-table fixture |
| Q3 | Should the language engine ship as an LSP server in v0.10? | Reach (VS Code, Zed, Neovim users) | Not for v0.10; the crate boundary keeps it possible (§14) |
| Q4 | Paid/sponsor features? | Sustainability | Out of scope for this document; AGPL-3.0 for everything here |

## 14. Beyond v0.10

Ordered by expected value:

1. **More engines:** DuckDB (embedded, easy), SQL Server, ClickHouse, then Oracle, Snowflake, BigQuery, Redshift. Each enters at Tier 2.
2. **`saveslot-lsp`:** the language engine as an LSP server for other editors, using the same persisted models.
3. **WASM plugin API** (CU-8): drivers, extractors, inspections, and tool windows as sandboxed plugins.
4. **Kerberos/GSSAPI** (CN-16), LDAP-backed auth flows.
5. **Tier 2 → Tier 1** promotion for MySQL/MariaDB (routine debugging excluded).
6. **Notebook-style SQL documents** mixing queries, results, charts, and Markdown.
7. **Localization** of the UI.
8. **Integrated terminal** (WS-8).
9. **AI assistant** (AI-1–AI-6): parked until the owner schedules it; the plan is kept in [Parked: AI assistant](phases/later/ai-assistant.md).

### 14.1 v0.11 "Reach" (sketch)

A sketch, with draft phase files: [Phase 19: DuckDB](phases/v0.11/phase-19-duckdb.md), [Phase 20: language server](phases/v0.11/phase-20-language-server.md) and [Phase 21: carry-over, field fixes and release](phases/v0.11/phase-21-carry-over-and-release.md), with [Phase 21a: signed builds](phases/v0.11/phase-21a-signed-builds.md). What slips out of v0.10 decides the first part of v0.11, so the phases are revised at v0.10 feature freeze. The theme is reach: one more engine and one more editor host, both additive, so neither touches the formats and names frozen by the stability promises (§11.4).

| Part | Scope | Notes |
|---|---|---|
| **Faster CSV imports** | 10 million rows take 2.5 times as long as with `psql \copy` in v0.10 ([phase 21.5](phases/v0.11/phase-21-carry-over-and-release.md#215-faster-csv-imports-priority)) | Priority: the first work after v0.10 |
| **Carry-over** | What moved out of v0.10 at the freeze: signing, automatic updates, package managers, a documentation site ([phase 21.1](phases/v0.11/phase-21-carry-over-and-release.md#211-carry-over-from-v010)) | Comes next; sizes the rest |
| **Load more rows** | A console result cut off at the row limit loads more in place ([phase 21.6](phases/v0.11/phase-21-carry-over-and-release.md#216-load-more-rows-of-a-query-result)) | The statement runs again with a higher limit; no driver changes |
| **DuckDB at Tier 2** | Driver, dialect, object model, conformance suite, grid, language engine; query Parquet, CSV and JSON files in place | Embedded like SQLite: an engine on its own OS thread behind `SessionHandle` (ADR-018). Its types (`LIST`, `STRUCT`, `MAP`, `UNION`, `HUGEINT`) test `type_map` and the typed value layer |
| **`saveslot-lsp`** | Completion, resolution, diagnostics and formatting for other editors (Zed, VS Code, Neovim), from the cached object model in `saveslot.db` | Read-only and offline: no live connection, no passwords. Needs a dependency rule for the new crate and a read-only store API |
| **Field fixes** | Bugs, managed-cloud quirks and large-catalog performance reported after v0.10 | Held capacity (about a third): with no telemetry, user reports are the only signal |

- **Spikes first:** the `duckdb` crate's bundled C++ build (binary size, compile time, cross-platform CI), with an ADR on how it is built and linked; the LSP's server crate and how it finds and reads a workspace's cached models.
- **Exit criteria (draft):** DuckDB passes the conformance suite and the language corpus thresholds at Tier 2; a Parquet file browses and filters without being imported; `saveslot-lsp` serves completion within the §9 budget on the 10k-table fixture in at least two other editors, without opening a connection.
- **Not in v0.11:** the WASM plugin API (CU-8) waits for extension requests the declarative extension points cannot meet, because a plugin interface adds a second stability surface right after the first is frozen. Notebook documents and MySQL/MariaDB to Tier 1 are v0.13 candidates (§14.2). The AI assistant stays parked.

### 14.2 v0.12 "Real servers" (sketch)

A sketch for after v0.11, with draft phase files: [Phase 22: real servers](phases/v0.12/phase-22-real-servers.md). It is revised at v0.11 feature freeze. The theme is working with the servers people actually run, for developers and for those who run them.

| Part | Scope | Notes |
|---|---|---|
| **SSH tunnels** (CN-3) | One or more SSH servers, agent, keys, one-time codes, `~/.ssh/config`, strict host keys; every engine, cancel and dump tools included | Left over from v0.2. Can move up to v0.11 if there is room |
| **Cloud sign-in** (CN-9) | AWS, Google Cloud and Azure through their own command-line tools, with tokens renewed as needed | Left over from v0.2. Only over TLS that checks the server |
| **Live overview** (AD-8) | Vital figures over time on PostgreSQL, CockroachDB, MySQL and MariaDB, kept on this computer for 7 days | An exception to ADR-055: reads only while the overview is open |
| **Field fixes** | Reports about v0.11 | About a third of the release |

- **Not in v0.12:** alerts and watching servers while SaveSlot is closed; figures of the machine. Notebook documents and MySQL/MariaDB to Tier 1 become v0.13 candidates.
- **Redis** and similar stores were considered for v0.12 on 2026-12-26 and dropped by the owner.
