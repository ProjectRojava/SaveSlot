# SaveSlot: Design Document (v0.1 Beta)

| | |
|---|---|
| **Status** | v0.1 as built (beta.1). Deviations from the original plan are listed at the end of this table; the ADRs in `docs/decisions/` hold the reasoning. |
| **Target release** | v0.1.0-beta |
| **Databases in scope** | PostgreSQL, CockroachDB |
| **Last updated** | 2026-12-02 |
| **Implementation plan** | [Phase index](README.md#implementation-phases) |
| **As-built deviations** | Bounded fetch uses a `LIMIT n+1` sub-select, not cursors (ADR-008; CockroachDB cursors are eager and uncancellable). Streaming export wraps the statement in a text-cast select over the extended protocol (ADR-011). Row identity and DDL follow ADR-009; editing follows ADR-010. Settings are a dialog, not a tab (ADR-011). Windows has a zip, no MSI; macOS has per-architecture archives, not a universal binary. Phase 7 accessibility and several §14 performance measurements are not done (see `docs/perf/beta-baseline.md`). |

---

## 1. Summary

SaveSlot is an open-source (AGPL-3.0), native desktop database client written in Rust. Its UI uses [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui), the GPU-accelerated UI framework behind the Zed editor, together with [GPUI Kit](https://gpui-kit.com) (formerly *gpui-component*, by Longbridge). GPUI Kit provides ready-made components that a database client needs: a virtualized data table, a code editor with tree-sitter highlighting, a tree, dock and resizable panels, dialogs, menus, and notifications. The v0.1 beta targets **PostgreSQL** and **CockroachDB**. CockroachDB speaks the PostgreSQL wire protocol (pgwire), so one driver can serve both, with a thin *dialect* layer for the places where they differ.

The beta should be good enough to replace `psql`/`cockroach sql` plus a spreadsheet for everyday table work. You can connect, browse schemas, view and filter table data, run SQL, inspect table structure, edit rows safely, and export results.

## 2. Goals and non-goals

### 2.1 Goals for v0.1 beta

1. **Connection management**: create, edit, test, and delete saved connection profiles. Passwords go in the OS keychain. TLS is supported, including CockroachDB Cloud's `verify-full`.
2. **Schema browser**: a lazy-loaded tree of database → schema → tables / views / materialized views, with a filter box.
3. **Table data viewer**: a paginated, virtualized grid with click-to-sort, a `WHERE` filter, NULL distinction, an estimated row count, and cell copy.
4. **SQL editor**: syntax highlighting, run the statement at the cursor, run a selection, or run the whole script. It supports multiple result sets, cancellation, timing, error positions, and query history.
5. **Table structure view**: columns, types, defaults, nullability, primary and foreign keys, indexes, check constraints, and reconstructed DDL.
6. **Safe data editing**: inline update, insert, and delete for tables with a primary key. Changes are buffered, a SQL preview is shown, edits apply in a single transaction with optimistic concurrency checks, and CockroachDB retries are automatic.
7. **Export**: CSV and JSON export of a result set or a whole table/query (streamed).
8. **Safety rails**: per-connection read-only mode and an environment color tag (e.g. red for "production").
9. **Cross-platform**: Linux, macOS, and Windows builds published on GitHub Releases. Minimum platforms follow GPUI Kit's requirements: **macOS 15+**, **Windows 10+**, and **Linux with Wayland or X11 and a working Vulkan driver**. Phase 0 confirms these.

### 2.2 Non-goals for v0.1 (explicitly deferred)

- Databases other than PostgreSQL and CockroachDB (MySQL, SQLite, and others come later through the same driver trait).
- Visual schema editing (ALTER TABLE through forms), an ER diagram, or a query builder.
- Autocomplete beyond keywords. Schema-aware completion is a post-0.1 goal.
- SSH tunnels, proxy support, and cloud IAM authentication.
- Query plan visualization (`EXPLAIN` output is shown as plain text only).
- Import (CSV → table), backup/restore, and user/role management.
- Plugins, scripting, and themes beyond light and dark.
- Code signing and notarization (beta builds are unsigned and documented as such).

## 3. Users and core workflows

**Primary user:** a developer or DBA who works with Postgres or CockroachDB daily and wants a fast, native, keyboard-friendly client.

| # | Workflow | Must feel like |
|---|---|---|
| W1 | Add a connection from a URL or a form, test it, save it | < 30 s, with clear errors |
| W2 | Open a table, scroll 100k rows, sort, filter | instant scroll, < 1 s page load on LAN |
| W3 | Write a query, run it, read results and errors | errors point at the line and column |
| W4 | Fix a few values in a table and apply | never silently overwrite a concurrent change |
| W5 | Export a query result to CSV | streams, does not load everything into RAM |
| W6 | Cancel a runaway query | the UI never freezes; cancel works within ~1 s |

## 4. Target databases and compatibility

### 4.1 Supported versions

- **PostgreSQL:** all community-supported major versions at release time (currently 15–18, plus 19 if it ships before the beta; see the [PostgreSQL versioning policy](https://www.postgresql.org/support/versioning/)).
- **CockroachDB:** the two most recent major releases at beta time. CI runs both.

The exact matrix is fixed in [Phase 8](phases/v0.1/phase-8-beta-release.md) and documented in the README.

### 4.2 PostgreSQL vs. CockroachDB: differences that matter to us

| Area | PostgreSQL | CockroachDB | Design response |
|---|---|---|---|
| Detection | `version()` → `PostgreSQL 17.x …` | `version()` → `CockroachDB CCL v…` | `ServerFlavor` detected on connect and stored on the session |
| Databases | One connection = one database | Cross-database names (`db.schema.tbl`) are allowed | Uniform model: **one session per (profile, database)** |
| Tables without PK | Possible | Every table has a PK. Without one, a hidden `rowid` column is the PK | PG: read-only grid. CRDB: use `rowid` as the row identity |
| Hidden columns | None | `rowid` and others (`SHOW COLUMNS … is_hidden`) | Hidden by default, toggle to show |
| Row-count estimate | `pg_class.reltuples` | Table statistics (`crdb_internal.table_row_statistics` / `SHOW STATISTICS`) | `Dialect::estimate_row_count` |
| Transaction retries | Rare (only at SERIALIZABLE) | Common: SQLSTATE `40001` under contention | Automatic bounded retry for *SaveSlot-generated* edit transactions only |
| Query cancel | pgwire CancelRequest | pgwire cancel (recent versions) + `CANCEL QUERY` | Try the pgwire cancel token first, fall back to `CANCEL QUERY` when flavor = CRDB |
| Catalogs | `pg_catalog`, `information_schema` | Mostly compatible, plus `crdb_internal` | Introspection uses `information_schema` + `pg_catalog`, and dialect overrides where needed |
| DDL text | Reconstructed from catalogs | `SHOW CREATE TABLE` | `Dialect::table_ddl` |
| Sequences/identity | `serial`, `IDENTITY` | `unique_rowid()`, `gen_random_uuid()`, sequences | Treat any column with a default as "may be omitted on insert" |
| Index types | btree, gin, gist, brin, hash… | primary, secondary, inverted, hash-sharded, partial | Show the type string as-is, without normalizing |

**Rule:** all dialect differences live in one module (`saveslot-pg::dialect`). Neither the UI nor the core model may branch on the flavor directly.

## 5. Architecture

### 5.1 Workspace layout

The repo becomes a Cargo workspace. The existing single-crate `rojava-db-client` turns into the app crate.

```
SaveSlot/
├── Cargo.toml                  # [workspace]
├── crates/
│   ├── saveslot-core/          # DB-agnostic model + traits. No UI, no driver deps.
│   │   ├── model.rs            #   ConnectionProfile, ObjectRef, ColumnMeta, ResultSet, Value…
│   │   ├── driver.rs           #   trait Driver / trait Session
│   │   ├── sql/                #   lexer, statement splitter, identifier quoting
│   │   ├── edit.rs             #   ChangeSet → SQL plan (pure, heavily unit-tested)
│   │   └── error.rs            #   DbError, CoreError
│   ├── saveslot-pg/            # PostgreSQL + CockroachDB driver (tokio-postgres + rustls)
│   │   ├── connect.rs          #   config, TLS, session parameters
│   │   ├── session.rs          #   connection actor
│   │   ├── introspect.rs       #   catalog queries
│   │   └── dialect.rs          #   Postgres vs Cockroach differences
│   ├── saveslot-store/         # config files, keychain, query history
│   └── saveslot-app/           # GPUI + GPUI Kit application (binary "saveslot")
│       ├── main.rs             #   Application::new(), assets, keymap, open window wrapped in Root
│       ├── globals.rs          #   AppState global: store, settings, driver runtime
│       ├── actions.rs          #   actions!(…) definitions
│       ├── keymap.rs           #   KeyBindings per platform + key contexts
│       ├── connection_manager/ #   start screen view entities
│       ├── main_window/        #   main window entity: dock/resizable layout, tab bar, status bar
│       ├── workspace_state/    #   the open workspace (a folder of SQL): file index, Git status
│       ├── sidebar/            #   schema tree (GPUI Kit Tree)
│       ├── table_tab/          #   data / structure / DDL views
│       ├── query_tab/          #   SQL editor (GPUI Kit Editor) + results
│       ├── grid/               #   TableDelegate impls (paged table data, result sets)
│       └── theme.rs            #   theme selection + env-tag colors
├── docs/
└── dev/docker-compose.yml      # postgres + cockroach for local & CI tests
```

**Why split crates?** `core` and `pg` can be tested without a GUI, `core` stays free of `tokio-postgres` so a second driver can be added later, and compile times stay manageable as the UI grows. GPUI is a large dependency, so keeping it out of `core`, `pg`, and `store` also keeps their test cycles fast.

The existing `fonts/icons.ttf` is no longer needed, because GPUI Kit bundles the Lucide SVG icon set (`IconName`). Phase 0 removes it.

### 5.2 Layer diagram

```mermaid
flowchart TB
    subgraph app["saveslot-app (GPUI + GPUI Kit)"]
        UI[Entities & Render views] -->|actions / events| U[Entity handlers]
        U -->|cx.spawn&#40;await&#41;| H[SessionHandle]
    end
    subgraph core["saveslot-core"]
        T[trait Driver / Session]
        M[model · sql splitter · edit planner]
    end
    subgraph pg["saveslot-pg (own tokio runtime)"]
        A[Session actor<br/>tokio task] --> C[tokio_postgres::Client]
        D[Dialect: Postgres / Cockroach]
    end
    subgraph store["saveslot-store"]
        F[(config TOML)]
        K[(OS keychain)]
        Q[(history JSONL)]
    end
    H -.mpsc.-> A
    U --> store
    app --> core
    pg --> core
    C -->|pgwire + TLS| DB[(PostgreSQL / CockroachDB)]
```

### 5.3 Key dependencies

| Purpose | Crate | Notes |
|---|---|---|
| GUI framework | GPUI (pinned snapshot `gpui-pre`, re-exported by GPUI Kit) | Zed's UI framework: entities, `Render`, actions/keybindings, its own executors. Pinned to the exact version GPUI Kit uses |
| Components | `gpui-kit` (formerly `gpui-component`; 0.12.0 at time of writing), features `tree-sitter-sql` | `DataTable`, `Editor`, `Tree`, `Input`, `Select`, `Checkbox`, `Switch`, `DockArea` / `h_resizable`, `Tabs`, `Sidebar`, dialogs, popup/context menus, notifications, Lucide icons. **Pin exactly (`=x.y.z`)**: it releases weekly and the API moves |
| Async runtime (DB side) | `tokio` (multi-thread runtime owned by `saveslot-pg`) | GPUI has its own executors and no tokio integration, so DB I/O runs on a dedicated tokio runtime (§6.2) |
| DB protocol | `tokio-postgres` | Pure Rust pgwire, handles both PG and CRDB |
| TLS | `rustls` + `tokio-postgres-rustls` + `rustls-native-certs` / `webpki-roots` | No OpenSSL, so cross-platform builds stay simple |
| Secrets | `keyring` | Secret Service (Linux), Keychain (macOS), Credential Manager (Windows) |
| Config paths | `directories` | XDG / AppData / Application Support |
| Serialization | `serde`, `toml`, `serde_json` | |
| CSV | `csv` | |
| Errors | `thiserror` (libs), `anyhow` (app edges only) | |
| Logging | `tracing`, `tracing-subscriber`, `tracing-appender` | Rolling log file |
| URL parsing | `url` | `postgres://` / `postgresql://` connection strings |
| File dialogs | GPUI's platform path prompts; `rfd` as a fallback | For the CA/cert pickers and export destination |
| Tests | `tokio::test`, `insta` (snapshots of generated SQL), `testcontainers` *or* docker-compose, GPUI test harness | See §15 |

### 5.4 Why GPUI + GPUI Kit

The two hardest UI pieces of a database client are a grid that stays fast with very large tables and a real code editor. GPUI Kit ships both (`DataTable`, `Editor` with tree-sitter highlighting and a claimed stable performance at 200K lines), so Phases 3 and 4 become integration work instead of widget-building. GPUI is proven in a demanding desktop app (Zed), and GPUI Kit is used in production by Longbridge Pro, a data-heavy trading app. Both are Apache-2.0, which is compatible with SaveSlot's AGPL-3.0.

The costs are an API that still moves (R1), a higher platform floor (R7), a second async runtime (R8), and a smaller community (R9). Alternatives considered:

| Option | Why not (for v0.1) |
|---|---|
| iced | No built-in virtualized data table; its code editor is basic. The grid would be the largest single piece of work |
| egui | Fast to build with and has a virtualized table, but immediate mode fits complex multi-tab app state less well, and the look is tool-like rather than product-like |
| Slint | Stable and accessible, but no syntax-highlighting code editor; that would become the custom piece |
| GTK4 / Relm4 | Excellent on Linux, weaker on macOS and Windows |
| Tauri / Dioxus (webview) | Richest component ecosystem, but the UI would be web code rather than native Rust |

This choice is recorded as ADR-002 in Phase 0, together with the spike results that confirm it.

## 6. Runtime and concurrency model

### 6.1 GPUI application model

GPUI is retained-mode and entity-based, not a single message loop:

- **State lives in entities.** Each long-lived piece of UI state is an `Entity<T>` created with `cx.new(…)`: `Workspace`, `SchemaSidebar`, `TableTab`, `QueryTab`, `ConnectionManager`, and `ProfileConnections` (which owns the session handles for one profile). Views implement `Render`, and `cx.notify()` marks them for re-render.
- **App-wide state** (store, settings, the driver runtime) is a GPUI *global* (`AppState`), set once in `main`.
- **Communication between entities** uses typed events (`EventEmitter<E>` + `cx.subscribe`). For example, `QueryTab` emits `DdlExecuted`, and `SchemaSidebar` subscribes to mark the database stale. Cross-cutting commands are **actions** (`actions!(saveslot, [RunStatement, RunAll, CancelQuery, …])`) bound to keys in key contexts (§11.2).
- **Async work** runs with `cx.spawn(async move |this, cx| { … })`. The closure awaits a `SessionHandle` future, then calls `this.update(cx, |tab, cx| { …; cx.notify() })` on a `WeakEntity`, so a closed tab simply ignores the result. **Nothing blocks the foreground thread.**
- **Stale results:** each entity stores its in-flight load as `Option<Task<()>>`. Starting a new load replaces the field, and dropping a GPUI `Task` cancels it, so a superseded result never applies. Dropping the task does *not* stop the server-side query. Long-running queries are also cancelled explicitly via `SessionHandle::cancel()` (§6.3).
- Large values shared between the driver and the UI (`ResultSet`, errors) are wrapped in `Arc<…>`. Cell text is stored as `Arc<str>`, which converts to GPUI's `SharedString` without copying.

### 6.2 Bridging GPUI and tokio

GPUI runs futures on its own foreground and background executors. `tokio-postgres` needs a tokio runtime. GPUI Kit documents no tokio integration, so SaveSlot keeps the two runtimes strictly separate:

- `saveslot-pg` owns a **`DriverRuntime`**, a tokio multi-thread runtime (2 worker threads by default) created at startup and stored in the `AppState` global. All sockets, TLS, and session actors run there.
- `SessionHandle` methods return futures that only await `tokio::sync` channels (`mpsc` send, `oneshot` receive). Those primitives are runtime-agnostic, so the futures can be awaited safely inside `cx.spawn` on GPUI's executor. **No tokio-dependent future is ever polled by GPUI.**
- Shutdown: on app quit, close the sessions (best-effort `Terminate` messages), then call `shutdown_timeout(2s)` on the runtime.
- Phase 0 spike S7 validates this bridge (including cancel and shutdown) before any feature work.

### 6.3 Session actor

`tokio_postgres::Client` is used from one owning task per session:

```
SessionHandle (Clone, cheap)          Session actor (tokio task)
 ├─ tx: mpsc::Sender<Command>  ───▶   loop { cmd = rx.recv() → execute → reply via oneshot }
 ├─ cancel: CancelToken                owns tokio_postgres::Client
 ├─ info: Arc<ServerInfo>              connection future spawned alongside
 └─ state: watch::Receiver<SessionState>   (Idle | Busy | InTransaction | Broken)
```

- **Commands** are `Query { sql, limits }`, `Execute`, `Introspect(…)`, `ApplyChanges(plan)`, `Begin/Commit/Rollback`, and `Close`. Each carries a `oneshot::Sender` for the reply. Streaming results (export) use an `mpsc` channel of row batches.
- **Cancel** bypasses the queue. `SessionHandle::cancel()` uses the stored `CancelToken` over a separate socket, with the CockroachDB `CANCEL QUERY` fallback.
- **Liveness:** if the connection future ends, the actor flips state to `Broken`. The UI shows "Disconnected – Reconnect". Reconnecting never happens silently in the middle of a transaction.

### 6.4 Session topology

For each open connection profile:

| Session | Count | Purpose |
|---|---|---|
| Metadata session | 1 per (profile, database) | Introspection and table-data paging. Short queries only |
| Query session | 1 per SQL editor tab (lazy) | The user's SQL. Owns any transaction the user opens with `BEGIN`, so tabs are isolated like separate `psql` windows |
| Edit session | Borrowed from the metadata session per apply | Runs the SaveSlot-generated edit transaction |
| Export session | 1 per running export (ephemeral) | Long streams that must not block browsing |

The maximum number of sessions per profile is configurable (default 8). The connection manager shows the live count.

### 6.5 Session initialization

On connect, SaveSlot runs these settings to make text output deterministic and identify itself:

```sql
SET application_name = 'SaveSlot';
SET DateStyle = 'ISO, YMD';
SET IntervalStyle = 'postgres';   -- decided in Phase 3 (Q2): `1 day 02:03:04` reads better in a grid than ISO `P1DT2H3M4S`
SET extra_float_digits = 3;       -- floats round-trip exactly as text
SET bytea_output = 'hex';
SET TimeZone = '<setting: UTC or local>';
-- read-only profiles only:
SET default_transaction_read_only = on;
```

Each `SET` is tolerant: if a server rejects one (CRDB variant differences), it is logged and skipped, except `default_transaction_read_only`. **If read-only mode cannot be enforced, the connection fails** instead of silently allowing writes.

## 7. Data access layer

### 7.1 Core traits (sketch)

```rust
// saveslot-core::driver
#[async_trait] // or native async fn in traits + boxed futures
pub trait Driver: Send + Sync {
    fn kind(&self) -> DriverKind;                                   // Postgres-wire
    async fn connect(&self, p: &ConnectionProfile, db: &str, secret: Secret)
        -> Result<Box<dyn Session>, DbError>;
}

pub trait Session: Send + Sync {
    fn info(&self) -> &ServerInfo;                                  // flavor, version, user, db
    async fn list_schemas(&self) -> Result<Vec<SchemaInfo>, DbError>;
    async fn list_relations(&self, schema: &str) -> Result<Vec<RelationInfo>, DbError>;
    async fn describe_table(&self, t: &ObjectRef) -> Result<TableDescription, DbError>;
    async fn table_ddl(&self, t: &ObjectRef) -> Result<String, DbError>;
    async fn fetch_page(&self, req: PageRequest) -> Result<ResultSet, DbError>;
    async fn estimate_rows(&self, t: &ObjectRef) -> Result<Option<i64>, DbError>;
    async fn run_script(&self, sql: &str, opts: RunOptions) -> Result<Vec<StatementOutcome>, DbError>;
    async fn apply(&self, plan: EditPlan) -> Result<ApplyReport, DbError>;
    fn stream(&self, sql: &str, batch: usize) -> RowStream;        // export
    fn cancel(&self);
}
```

The UI talks to `SessionHandle`, which implements these as messages to the actor. Only `saveslot-pg` knows about `tokio_postgres`.

### 7.2 Value representation: text protocol first

A generic client must display *any* type (arrays, ranges, `inet`, `jsonb`, PostGIS, CRDB-specific types) without a Rust decoder for each one. SaveSlot therefore **reads values in PostgreSQL's text format**:

- Reads go through the *simple query* protocol, which returns every value as text. Column type OIDs and source table/column ids come from a `prepare()` of the same statement where possible. The type name is resolved through a per-session cached `pg_type` lookup.
- In-memory cell representation:

  ```rust
  pub enum Cell { Null, Text(Box<str>) }        // ~16 bytes + payload
  pub struct ColumnMeta { name, type_oid, type_name, table_oid: Option<u32>, column_id: Option<i16>, ... }
  pub struct ResultSet { columns: Arc<[ColumnMeta]>, rows: Vec<Box<[Cell]>>, truncated: bool, elapsed: Duration }
  ```

- Writes send values **as text parameters with explicit casts**, e.g. `UPDATE t SET c = $1::text::<column_type> WHERE pk = $2::text::<pk_type>`. The server parses the text exactly as it would a literal, which keeps a lossless round-trip with what was displayed and avoids SQL injection entirely.
- Display formatting (right-aligned numbers, truncated long text, `NULL` badge, bytea preview, JSON pretty-print in the cell inspector) is decided from `type_name`. Only the *display* changes, never the stored text.

> **Phase 0 outcome (ADR-003):** confirmed. Text values via `simple_query`; bounded fetches **must** use `DECLARE … NO SCROLL CURSOR` + `FETCH n` (dropping an extended-protocol stream wedges the connection on both servers); `Column::table_oid()/column_id()` available from `prepare()`; pgwire cancel works on PG and CRDB. Simple-query rows carry no type OIDs, so metadata comes from a separate `prepare()`.
>
> *Original spike brief:* confirm the exact `tokio-postgres` APIs available (`simple_query` / `simple_query_raw` streaming, `Column::table_oid()` / `column_id()`, `CancelToken`) and that CockroachDB returns the same text formats. If a gap appears, the fallback is a `DECLARE … CURSOR` + `FETCH n` approach, which both databases support.

### 7.3 Introspection

Introspection queries live as `.sql` files in `saveslot-pg/queries/`, loaded with `include_str!`, each with a dialect variant where needed:

| Query | Source (PG) | CRDB override |
|---|---|---|
| databases | `pg_database` (not templates, `datallowconn`) | `SHOW DATABASES` or `crdb_internal.databases` |
| schemas | `pg_namespace` minus `pg_toast*`, `pg_temp*`; system schemas grouped | also hide `crdb_internal`, `pg_extension` under "System" |
| relations | `pg_class` (`relkind` r, p, v, m, f) + comment | same via pg_catalog compatibility |
| columns | `pg_attribute` + `pg_attrdef` + `format_type()` | `information_schema.columns` incl. `is_hidden` |
| constraints | `pg_constraint` + `pg_get_constraintdef()` | same, verify output |
| indexes | `pg_index` + `pg_get_indexdef()` | `SHOW INDEXES` / `crdb_internal.index_columns` |
| row estimate | `pg_class.reltuples` | table statistics |
| DDL | reconstructed (columns + constraints + indexes) | `SHOW CREATE TABLE` |

Results are cached per session in a `SchemaCache` with explicit invalidation (a refresh button, after a DDL statement runs in an editor tab, and after edit-apply for row counts).

### 7.4 Identifier quoting

All generated SQL quotes identifiers with `quote_ident` semantics: wrap in `"` and double any embedded `"`. **There is no string interpolation of values anywhere.** Values are always bound parameters. The one exception is the user-typed `WHERE` filter, which is the user's own SQL and is sent as-is inside a wrapping query (§9.2).

## 8. SQL execution

### 8.1 Statement splitting

`saveslot-core::sql::lexer` is a small hand-written lexer, not a full parser. It understands:

- `'strings'` with `''` escapes, `E'…'` escape strings, `"identifiers"`
- `$tag$ dollar quoting $tag$`
- `-- line` and `/* nested /* block */ comments */`
- `;` as a statement terminator only outside those constructs

It produces `Vec<StatementSpan { range, kind_hint }>`. That drives "run statement at cursor", "run all", per-statement result tabs, and mapping a server error `position` back to an editor line and column. `kind_hint` (the first keyword: SELECT, WITH, INSERT, BEGIN, …) is advisory only. It is used for UI hints such as "this returns rows" and for DDL-triggered cache invalidation.

### 8.2 Running statements and the row cap

- Statements in a script run **sequentially on the tab's query session**. Execution stops at the first error by default; a "continue on error" toggle is available.
- Each row-returning statement collects up to **`max_rows`** (default 1,000, configurable). If more rows exist, the result is marked `truncated` and the UI offers "Fetch all (may be large)" and "Export…". Collection stops by streaming and cancelling once the cap is hit, or by the cursor fallback. Either way, the client never buffers an unbounded result.
- Non-row statements show the command tag (`UPDATE 42`) and elapsed time.
- Notices (`RAISE NOTICE`, warnings) are captured into a Messages tab.
- **Transactions:** if the user runs `BEGIN`, the tab shows an "In transaction" badge with Commit and Rollback buttons. Closing the tab or disconnecting with an open transaction asks for confirmation. The default is rollback.

### 8.3 Errors

`DbError` keeps the full server error: SQLSTATE `code`, `severity`, `message`, `detail`, `hint`, `position`, `where`, `schema/table/column/constraint`. The editor underlines the error position. The error panel shows all fields and copies them as text.

### 8.4 History

Every executed statement is appended to `history.jsonl` with these fields: timestamp, profile id, database, SQL text, duration, outcome (ok/error, rows), and whether it was truncated. History is searchable in a side panel and capped (default 10,000 entries, rotated). **No values from the edit grid or passwords are ever recorded.** Generated edit SQL is recorded with parameter placeholders only.

## 9. Table data viewer

### 9.1 Paging

- The page query is built from a `PageRequest { table, columns, order_by, filter, limit, offset }`:

  ```sql
  SELECT <quoted columns> FROM <quoted schema>.<quoted table>
  WHERE (<user filter>)        -- only if provided
  ORDER BY <sort or PK> LIMIT $1 OFFSET $2
  ```

- The default page size is 500 rows, and the grid fetches adjacent pages as you scroll (infinite scroll with a window of N pages kept in memory). OFFSET paging is simple and acceptable for v0.1. **Keyset pagination** (by PK) is a planned post-0.1 optimization for very large tables.
- Without an explicit sort, the order is the primary key (stable). For PG tables without a PK, there is no stable order. The UI notes that rows may shift.

### 9.2 Filtering and sorting

- A **filter bar** accepts a raw SQL boolean expression (`status = 'active' and created_at > now() - interval '7 days'`). It is wrapped in parentheses. Errors from it are shown inline.
- **Sort:** click a header to cycle asc → desc → none; shift-click adds a secondary sort.
- **Row count:** the estimate shows immediately ("≈ 1.2M rows"). An explicit "Count exact" button runs `count(*)`, and it can be cancelled.

### 9.3 Grid: GPUI Kit `DataTable` + SaveSlot delegates

The grid is GPUI Kit's **`DataTable`**, driven by SaveSlot's own `TableDelegate` implementations. SaveSlot does not build a grid widget from scratch. The table renders only the visible rows and supports fixed, resizable, and movable columns, row/column/cell selection modes, a context menu per row, sorting callbacks, and incremental loading.

> **Phase 0 outcome (spike S6, see decisions/spikes.md):** go. Frame cost is flat in rows and columns (both axes virtualized); a real 100k×30 window scrolled at p50 12 ms / p95 14 ms in release on Linux/Wayland. Gaps: no rectangular multi-cell selection (the delegate tracks its own range and paints it in `render_td`); inline `Input` focus/Enter/Esc/Tab handling is unverified until Phase 6.

Two delegates live in `saveslot-app::grid`:

| Delegate | Used by | Data source |
|---|---|---|
| `PagedTableDelegate` | Table data tab (Phase 3), editing (Phase 6) | Pages fetched on demand from the session (§9.1) |
| `ResultSetDelegate` | SQL editor results (Phase 4), structure tables (Phase 5) | An in-memory `Arc<ResultSet>` |

How SaveSlot uses the `TableDelegate` hooks:

| Delegate hook | SaveSlot behavior |
|---|---|
| `columns_count` / `column` | Columns from `ColumnMeta`, with a width restored from `state.json` or measured from a sample |
| `rows_count` | The known row count, or the estimate until the end of the table is reached |
| `render_td` | Renders the cell from a loaded page, or a placeholder while the page loads. Handles NULL badge, alignment by type, truncation, and edit-state tint (Phase 6) |
| `visible_rows_changed` / `load_more` / `has_more` | Drive the page prefetch and eviction window |
| `perform_sort` | Reissues the page query with the new `ORDER BY` |
| `context_menu` | Copy, Copy as…, Inspect, and (Phase 6) Set NULL, Set DEFAULT, Revert, Delete row |
| `fit_column` | Auto-width from loaded values |
| `cell_label` / `row_label` | Text for screen readers (AccessKit) |

`TableEvent`s (`DoubleClickedCell`, `ColumnWidthsChanged`, `SelectCell`, …) are subscribed to by the tab: a double-click opens the cell inspector, and changed widths are persisted.

Behavior SaveSlot adds on top of the table:
- NULL renders as a dimmed `NULL` badge, which is distinct from the empty string `''`.
- Long values are truncated with an ellipsis. Double-click or Enter opens a **cell inspector** dialog with the full value, a JSON pretty view, and a hex view for bytea.
- Copy uses TSV, so it pastes into spreadsheets.
- **Performance target:** 60 fps scroll at 100k loaded rows × 30 columns on a mid-range laptop.

**Not confirmed in the GPUI Kit docs, so the Phase 0 spike checks them:**
- Horizontal (column) virtualization for 100+ column tables.
- Custom header rendering (to show the type name and a PK icon under the column name).
- Rectangular multi-cell range selection.

For each gap the fallback is, in order of preference: contribute it upstream, wrap `DataTable` with SaveSlot logic (e.g. track range selection in the delegate), or build a narrow custom element on GPUI's `uniform_list` / virtual list for that one feature.

## 10. Data editing

### 10.1 Eligibility

A relation is editable only if **all** of these are true:

1. It is a base table (`relkind = 'r'` or partitioned `'p'`), not a view.
2. It has a **row identity**: a primary key, or a unique constraint whose columns are all NOT NULL. On CockroachDB, the hidden `rowid` PK counts.
3. The profile is not read-only.
4. Every identity column is present in the loaded result.

Otherwise the grid is read-only, and a banner explains why (for example, "No primary key: editing disabled").

### 10.2 Change buffer

Edits are **not applied immediately**. The grid keeps a `ChangeSet`:

```rust
pub enum RowChange {
    Update { identity: Vec<(ColId, Cell)>, original: Vec<(ColId, Cell)>, new: Vec<(ColId, CellInput)> },
    Insert { values: Vec<(ColId, CellInput)> },   // CellInput = Value(text) | Null | Default
    Delete { identity: Vec<(ColId, Cell)>, original: Vec<(ColId, Cell)> },
}
```

Modified cells are tinted, new rows are marked `+`, and deleted rows are struck through. The toolbar shows "3 pending changes · Review · Discard". Navigating away with pending changes prompts.

### 10.3 Planning and applying

The pure function `edit::plan(table_desc, changeset) -> EditPlan` produces parameterized statements:

```sql
UPDATE "public"."users"
   SET "email" = $1::text::text
 WHERE "id" = $2::text::bigint
   AND "email"::text IS NOT DISTINCT FROM $3::text          -- optimistic check on edited columns
RETURNING 1;
```

- **Optimistic concurrency:** UPDATE and DELETE include the original text value of each edited (or, for delete, all comparable) column. Comparison happens via `::text` so it works for types without `=` (json, point). If a statement affects ≠ 1 row, the whole apply **rolls back**, and the conflicting row is highlighted: "Row changed or deleted by someone else. Reload?"
- **Review dialog:** shows the SQL with placeholders and values in a side column. "Copy SQL" gives a literal-inlined script for manual use.
- **Transaction:** `BEGIN; <statements…>; COMMIT;` on one session. On any error, it rolls back and reports which change failed.
- **CockroachDB retries:** if SQLSTATE `40001` (`restart transaction`) occurs, the transaction is retried from `BEGIN` up to 5 times with jittered backoff. This is safe because the plan is re-executed from scratch and the optimistic checks re-validate. Retries apply only to SaveSlot-generated plans, never to user scripts.
- **After apply:** the affected page is re-fetched, and `RETURNING *` (where cheap) refreshes inserted rows, so generated defaults (`gen_random_uuid()`, `unique_rowid()`, serials) show up.

### 10.4 Value editing UX (v0.1)

- Text input for all types. The server validates via the cast, and errors map back to the cell.
- Boolean columns get a checkbox toggle. Each cell has a context-menu item for **Set NULL**, and for inserts also **Set DEFAULT**.
- Multi-line, JSON, and long text edit in the cell inspector.
- Generated or identity `ALWAYS` columns are read-only in the grid.

## 11. UI design

### 11.1 Screens

1. **Connection manager** (start screen): a list of saved profiles with environment color tags, plus New, Edit, Duplicate, Delete, Test, and Connect. It includes a "Paste connection URL" quick-add.
2. **Workspace** (per connected profile; multiple profiles can be open as top-level tabs):

```
┌─────────────────────────────────────────────────────────────────────────┐
│ ● prod-crdb (red tag) ▾  │ db: app ▾ │ ⟳  ▣ New query   ⚙              │  ← toolbar
├───────────────┬─────────────────────────────────────────────────────────┤
│ 🔍 filter      │ [users ×] [orders ×] [Query 1 ×]                        │  ← tab bar
│ ▾ app          ├─────────────────────────────────────────────────────────┤
│   ▾ public     │ Data │ Structure │ DDL          WHERE [______________] ▶│
│     ▸ Tables   │┌────┬──────────┬──────────────────┬────────────┐       │
│       users    ││ #  │ id ▲     │ email            │ created_at │       │
│       orders   │├────┼──────────┼──────────────────┼────────────┤       │
│     ▸ Views    ││ 1  │ 1        │ a@example.com    │ 2026-…     │       │
│   ▸ analytics  ││ 2  │ 2        │ NULL             │ 2026-…     │       │
│               │└────┴──────────┴──────────────────┴────────────┘       │
│               │ ≈ 12,431 rows · page 1 · 2 pending · Review · Discard   │
├───────────────┴─────────────────────────────────────────────────────────┤
│ Connected · PostgreSQL 17.2 · user app_rw · 3 sessions · read-write     │  ← status bar
└─────────────────────────────────────────────────────────────────────────┘
```

3. **SQL editor tab:** a GPUI Kit `Editor` (`EditorState` with `.language("sql")`, line numbers, built-in search, tree-sitter highlighting via the `tree-sitter-sql` feature) on top, and results below in a `v_resizable` split: result tabs per statement, plus a Messages tab and a History side panel. Editor line decorations mark the current statement and error positions.

**Component mapping (GPUI Kit):**

| UI element | Component |
|---|---|
| Window root (required for dialogs and notifications) | `Root` |
| Sidebar / main split, editor / results split | `h_resizable` / `v_resizable` (or `DockArea` if dockable panels are wanted later) |
| Schema browser | `Tree` (`TreeState`, `TreeItem`), inside a `Sidebar` |
| Workspace and result tabs | `Tabs` / tab bar |
| Table data, query results, structure lists | `DataTable` (§9.3) |
| SQL editor, DDL viewer, cell inspector | `Editor` (read-only where appropriate) |
| Filter bar, form fields | `Input`, `Select`, `Checkbox`, `Switch` |
| Toasts | `window.push_notification(…)` / `Notification` |
| Confirmations, review dialog, inspector | `window.open_dialog(…)`, `AlertDialog` |
| Context and dropdown menus | `ContextMenuExt::context_menu`, `PopupMenu` |
| Loading indicators | `Spinner` |
| Icons | `Icon::new(IconName::…)` (bundled Lucide set) |

### 11.2 Conventions

- **Keyboard first:** `Ctrl+Enter` runs the statement at the cursor, `Ctrl+Shift+Enter` runs everything, `Esc` cancels, `Ctrl+T` opens a new query tab, `Ctrl+W` closes a tab, `Ctrl+S` opens the review of pending edits, `Ctrl+F` focuses the sidebar filter, and `F5` refreshes. On macOS, Cmd replaces Ctrl.
- **Shortcuts are GPUI actions.** Every command is an action from `actions!(saveslot, […])` with a row in the catalogue (`keymap/catalogue.rs`): its name, areas and description. An area is a GPUI **key context** (`MainWindow`, `Sidebar`, `SqlEditor`, `DataGrid`, …), and the innermost wins. The keys come from one table made of the preset and `keymap.toml` (ADR-100). Menus, hints and the shortcut list read that table.
- **Themes:** light and dark via GPUI Kit's `Theme` (`cx.theme()`, `ThemeRegistry`). Following the OS appearance is a goal; GPUI Kit's docs don't confirm it, so Phase 0 checks it. The environment color tag tints the toolbar and status bar so "production" is unmistakable.
- **Async feedback:** every long operation shows a spinner, elapsed time, and a Cancel button. Errors show as non-blocking toasts plus an inline panel. Modals are reserved for destructive confirmations.
- **Icons:** GPUI Kit's bundled Lucide icons (`Icon::new(IconName::Table)`), registered with `with_assets(...)` at startup. The database engines' own icons (ADR-088) and the pixel set (ADR-081) go through the app's own `AssetSource`.
- **Accessibility:** GPUI exposes an accessibility tree through AccessKit. SaveSlot sets labels on custom elements and implements `cell_label` in its table delegates. Screen reader behavior is checked manually per platform (Phase 7).

## 12. Persistence, secrets, and security

### 12.1 Files

Locations come from `directories::ProjectDirs` (e.g. `~/.config/saveslot/` on Linux):

| File | Content |
|---|---|
| `connections.toml` | Profiles: id (UUID), name, color tag, host, port, database, user, sslmode, CA path, read-only flag, options. **No passwords** |
| `settings.toml` | Theme, page size, max rows, timezone, font size |
| `keymap.toml` | The keymap preset and the user's own shortcuts (ADR-100) |
| `history.jsonl` | Query history (§8.4) |
| `state.json` | UI state: last opened profiles, column widths, sidebar width |
| `logs/saveslot.log.*` | Rolling logs |

Each file has a `version` field for forward migrations. Writes are atomic (write a temp file, then rename).

A **workspace** is a folder of SQL files with its shared settings in `.saveslot/` (ADR-085,
ADR-089). Its file index, local history, bookmarks and read-only Git status stay on the computer
that opens it: `saveslot.db` for history, `.saveslot/local/` for the index cache and bookmarks.

### 12.2 Secrets

- Passwords are stored in the OS keychain under service `saveslot`, account `<profile-uuid>`.
- If no keychain is available (e.g. a headless Linux box without Secret Service), the user is prompted on connect and can opt in to "remember for this session" (memory only). **There is never plaintext on disk.**
- Passwords in pasted URLs are moved to the keychain, and the URL is stored without them.
- Secret values are wrapped in a `Secret(String)` type that zeroizes on drop and whose `Debug` prints `***`.

### 12.3 TLS

`sslmode` values: `disable`, `prefer` (default for localhost), `require`, `verify-ca`, `verify-full` (the default for non-local hosts, and the documented requirement for CockroachDB Cloud). The CA is either the system roots or a user-specified CA file. Client certificates (`sslcert`/`sslkey`) are supported because CockroachDB self-hosted setups often use cert auth.

### 12.4 Threat model notes

- The database user is trusted by definition, since it is their database. Server-returned strings are untrusted only in the sense that they are rendered as text and never as markup.
- Generated SQL never interpolates values (§7.4).
- Logs never contain passwords or edit values. SQL text is logged only at `debug` level.

## 13. Error handling and logging

- Library crates use `thiserror` enums (`DbError`, `StoreError`, `CoreError`). The app maps them to user-facing `Notice { title, body, details, severity }`.
- Connection errors are classified for helpful messages: DNS failure, refused, timeout, TLS failure (with cause), auth failed, database does not exist, and too many connections.
- `tracing` spans per session and request id. A `--verbose` flag or `SAVESLOT_LOG=debug` raises the level. Help → "Open log folder".
- A panic hook writes a crash report to the log directory and shows a dialog on the next start.

## 14. Performance targets (beta)

| Metric | Target |
|---|---|
| Cold start to connection manager | < 500 ms |
| Connect + load schema tree (500 tables) | < 2 s on LAN |
| First page of table data (500 rows) | < 300 ms + query time |
| Scroll at 100k rows × 30 cols | 60 fps, no hitches |
| Memory for 100k × 30 text cells | < 300 MB |
| Export 10M rows to CSV | constant memory, limited by I/O and network |
| Cancel to idle | < 1 s |

## 15. Testing strategy

| Level | What | Where |
|---|---|---|
| Unit | lexer/splitter, identifier quoting, URL parsing, edit planner (snapshot SQL via `insta`), config migrations | `saveslot-core`, `saveslot-store` |
| Driver integration | connect/TLS, introspection, paging, run_script, cancel, apply, retries, streaming, against **real servers** | `saveslot-pg/tests`, gated by `SAVESLOT_TEST_PG_URL` / `SAVESLOT_TEST_CRDB_URL` |
| Fixtures | a shared schema with every common type, tables with and without PK, partitioned, views, mat views, generated columns, CRDB hidden `rowid` | `dev/fixtures/*.sql` |
| UI logic | Entity behavior (tab state machines, change buffers, delegates) tested with GPUI's test harness (`TestAppContext`, `#[gpui::test]`, GPUI Kit's `test-support` feature), dispatching actions and asserting state without a real window. Keep logic in plain structs where possible so it's testable without GPUI at all | `saveslot-app` |
| Manual | a per-phase checklist and the beta release checklist on all 3 OSes | Phase docs |
| CI | fmt, clippy (`-D warnings`), unit tests on Linux/macOS/Windows. Integration on Linux with PG (all supported majors) and CRDB (2 majors) as service containers. Linux runners need GPUI's system packages (Wayland/X11, xkbcommon, fontconfig, Vulkan loader) to build | GitHub Actions |

## 16. Packaging and release

- Versioning: SemVer, with `0.1.0-beta.N` for beta iterations.
- Build and publish with `cargo-dist` (or an equivalent GitHub Actions workflow) to GitHub Releases: Linux `x86_64`/`aarch64` tarballs (+ `.deb`, AppImage optional), macOS universal `.app` (macOS 15+, unsigned, documented Gatekeeper workaround), and Windows `.zip`/`.msi` (unsigned).
- `CHANGELOG.md` follows Keep a Changelog. The release notes include the supported version matrix and known limitations.

## 17. Risks and open questions

| # | Risk / question | Impact | Mitigation / decision point |
|---|---|---|---|
| R1 | GPUI / GPUI Kit API churn: GPUI Kit releases about weekly, depends on a pinned GPUI snapshot (`gpui-pre`), and was recently renamed from gpui-component | Rework of UI code on upgrade | Pin both exactly (`=x.y.z`) and commit `Cargo.lock`. Upgrade deliberately, once per phase at most, in its own PR. Keep GPUI types out of `core`/`pg`/`store` |
| R2 | `DataTable` gaps (column virtualization, custom headers, range selection; see §9.3) | Schedule for Phases 3 and 6 | Phase 0 spike S6 tests each one. Fallbacks listed in §9.3 |
| R3 | `tokio-postgres` API gaps (text streaming, table OIDs) | Design change in §7.2 | Phase 0 spike. Fallback: cursor + FETCH, and introspect column origin via catalogs |
| R4 | CockroachDB catalog incompatibilities | Wrong or missing metadata | Dialect overrides + CRDB fixtures in CI from Phase 2 |
| R5 | Keyring unavailable on some Linux setups | UX | Prompt-per-session fallback (§12.2) |
| R6 | SQL highlighting quality: depends on the `tree-sitter-sql` grammar, which may mis-highlight some Postgres/CockroachDB syntax | Cosmetic | Accept for beta. The statement splitter (§8.1) is SaveSlot's own lexer, so highlighting errors never affect execution |
| R7 | Platform floor: GPUI Kit targets macOS 15+, and Linux needs a working Vulkan driver | Older Macs, VMs, and some remote desktops can't run SaveSlot | Document the requirements in the README. Phase 0 tests a Linux VM without a GPU |
| R8 | Two async runtimes (GPUI executors + tokio) | Deadlocks or panics if a tokio future is polled on GPUI | Strict bridge rule in §6.2, spike S7, and a lint/review check that `saveslot-app` never depends on `tokio` directly except for `tokio::sync` |
| R9 | Smaller community and thinner docs than egui/iced | Slower answers to problems | Read Zed's and GPUI Kit's source and examples. Budget spike time in Phase 0 |
| Q1 | **Product naming**: "SaveSlot" vs "Rojava SaveSlot" vs crate `rojava-db-client` | Branding, binary name, config dir | Decide in Phase 0. This doc assumes binary `saveslot` and config dir `saveslot` |
| Q2 | IntervalStyle default (`iso_8601` vs `postgres`) | Display | **Decided in Phase 3: `postgres`** (see ADR-007) |
| Q3 | Telemetry | Privacy | **None** in v0.1 |

## 18. Phase overview

| Phase | Name | Outcome |
|---|---|---|
| 0 | [Foundations](phases/v0.1/phase-0-foundations.md) | Workspace, CI, test databases, app shell, tech spikes resolved |
| 1 | [Connections](phases/v0.1/phase-1-connections.md) | Save, test, and connect to PG and CRDB securely (TLS + keychain) |
| 2 | [Schema browser](phases/v0.1/phase-2-schema-browser.md) | Navigable tree of databases, schemas, and relations |
| 3 | [Table data viewer](phases/v0.1/phase-3-table-data-viewer.md) | Virtualized grid with paging, sort, filter, inspect, copy |
| 4 | [SQL editor](phases/v0.1/phase-4-sql-editor.md) | Run scripts, multiple results, cancel, errors, history |
| 5 | [Table structure](phases/v0.1/phase-5-table-structure.md) | Columns, constraints, indexes, DDL |
| 6 | [Data editing](phases/v0.1/phase-6-data-editing.md) | Safe buffered edits with optimistic concurrency and CRDB retries |
| 7 | [Export and polish](phases/v0.1/phase-7-export-and-polish.md) | CSV/JSON export, settings, shortcuts, error UX, performance pass |
| 8 | [Beta hardening and release](phases/v0.1/phase-8-beta-release.md) | Test matrix, packaging, docs, v0.1.0-beta tag |

Phases 0 → 1 → 2 are strictly sequential. After Phase 2, Phase 3 and Phase 4 can proceed in parallel (they share only the result model), and Phase 5 can start alongside them. Phase 6 depends on 3 and 5. Phase 7 depends on 3 and 4. Phase 8 comes last.

```mermaid
flowchart LR
    P0[0 Foundations] --> P1[1 Connections] --> P2[2 Schema browser]
    P2 --> P3[3 Data viewer]
    P2 --> P4[4 SQL editor]
    P2 --> P5[5 Structure]
    P3 --> P6[6 Editing]
    P5 --> P6
    P3 --> P7[7 Export & polish]
    P4 --> P7
    P6 --> P8[8 Beta release]
    P7 --> P8
```
