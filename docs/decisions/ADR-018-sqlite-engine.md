# ADR-018: SQLite engine — threading, cancel, values and errors

- **Status:** Accepted. Part of Phase 10 (10.1, 10.4). Builds on ADR-017.

## Threading
- `saveslot-sqlite` wraps one `rusqlite` connection in a synchronous `Engine` (bundled SQLite, no runtime of its own, depends only on `saveslot-core`).
- Each SQLite session is **one dedicated OS thread** that owns its `Engine` and serves the same `Command`s as the PostgreSQL actor (`saveslot-pg::session::sqlite`). The app keeps using `SessionHandle`; its futures still await only `tokio::sync` channels, so the UI thread and the driver runtime never block on SQLite. Engine-specific work (introspection, DDL) is sent to the thread as a boxed job; the PostgreSQL actor drops such a job, which the caller sees as `SessionClosed`.
- `saveslot-pg` therefore depends on `saveslot-sqlite` (crate graph: `saveslot-pg → saveslot-sqlite → saveslot-core`). The alternative, a second handle type in the app, would have duplicated every call site.
- `SessionHandle::connect` dispatches on the profile's engine; the file is opened (and checked to be a database) before the future resolves.

## Cancel and timeouts
- Cancel is `sqlite3_interrupt` through rusqlite's `InterruptHandle` (callable from any thread), wrapped in `Canceller::Sqlite`. It ends the running statement with `SQLITE_INTERRUPT`, reported as `57014`, so `cancel_until_idle` and the UI's cancel paths work unchanged.
- Statement timeouts use a progress handler (every 10,000 VM steps) that interrupts past a deadline; the message reads "statement timeout: cancelled after Ns" as on PostgreSQL. A per-request query timeout returns `CoreError::Timeout`.
- Locks: `busy_timeout` is 5 s; a statement still blocked after that fails with `55P03`.

## Opening
- Open modes: read-write (file must exist), read-only, create. No `SQLITE_OPEN_URI`: a path is always a path.
- Read-only profiles open with `SQLITE_OPEN_READONLY` and also set `PRAGMA query_only`, so SQLite itself refuses writes (`25006`); apply is refused before `BEGIN` as on the other engines. `Dialect::read_only_session_sql()` is `None` for SQLite.
- `PRAGMA foreign_keys` follows the profile (on by default); the journal mode is set only when the profile asks and the file is writable. The profile's startup script runs after that.

## Values, identity and editing
- Values are text: SQLite's own text conversion, blobs as `\x` + lower-case hex (like `bytea`). REALs are formatted by SQLite (a cached `CAST(? AS TEXT)`), so the grid, the page query and optimistic checks all see the same text.
- Attached databases are schemas (`main`, `temp` once used, attached names); the single database is `main`.
- Row identity: the primary key; for rowid tables without one, a hidden `rowid` column (or `_rowid_`/`oid` when a real column shadows it), mirroring CockroachDB's hidden `rowid`. `WITHOUT ROWID` tables use their key; virtual tables are read-only.
- Apply runs in `BEGIN IMMEDIATE`; a row-count mismatch is a conflict and rolls back everything. There are no retries (no serialization failures to retry), and a failed `COMMIT` rolls back and reports the error.

## Errors
- SQLite result codes map to SQLSTATEs so hints, conflict and cancel handling stay engine-neutral: interrupt `57014`, read-only `25006`, unique/primary key `23505`, foreign key `23503`, not null `23502`, check `23514`, busy/locked `55P03`, no such table `42P01`, no such column `42703`, syntax `42601`, already exists `42P07`, datatype mismatch `42804`, I/O `58030`, otherwise `42000`/`XX000`. The detail names the SQLite result code. The position is converted from SQLite's byte offset to a 1-based character index.

## Not done
- `ColumnMeta` keeps the declared type only; the grid does not yet show a value's storage class when it differs from the column's affinity.
- No `EXPLAIN ANALYZE` (SQLite has only `EXPLAIN QUERY PLAN`); no row estimates.
