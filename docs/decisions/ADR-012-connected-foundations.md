# ADR-012: Local store, password sources, proxies, transaction modes and console drafts (Phase 9, first slice)

- **Status:** Accepted. Phase 9 is only partly implemented; this ADR covers what exists. SSH tunnels, cloud IAM tokens, the dockable shell are **not** done; folders, the task manager, the services window and the new Settings window are in ADR-016.

## Local store (`saveslot.db`)
`rusqlite` with the `bundled` feature (SQLite with FTS5; no system library needed on any OS). WAL mode, one connection behind a mutex (every operation is a short statement), `PRAGMA user_version` migrations applied in order and append-only.
Tables: `history` (+ `history_fts`, an FTS5 **trigram** index, so substring search keeps working as it did with the old file: case-insensitive, any 3+ characters; shorter text uses `LIKE`), `console_drafts`, `kv`.
Opening never fails: a quick integrity check runs first; a damaged file is moved to `saveslot.db.corrupt-<ts>` (with its WAL files) and a fresh database is created; if even that is impossible an in-memory database is used and the user is told.
`history.jsonl` is imported once, in one transaction (bad lines skipped), then renamed `history.jsonl.imported`. Search over 100k entries stays under 100 ms (tested in a debug build). Retention: entry count (existing) and age in days (new).
`kv` and `task_log` from the phase plan are not used yet: `kv` exists for the layout, `task_log` was not created.

## Password sources
`AuthSource` on the profile: `Keychain` (default), `AskEveryTime` (never stored), `RememberUntilRestart`, `PgPass` (`PGPASSFILE` / `~/.pgpass`; refused when other users can read it, like libpq), `EnvVar { name }`, `Command { program, args }`.
Only the *reference* is saved. A command runs **without a shell**, with a 10 s limit, stdin closed, stderr discarded; its single-line stdout is the password; **no error message contains its output** (tested with a command that prints a canary and fails). Lookups run off the UI thread.
A `?password=` / `sslpassword` / `passfile` / token query parameter in a pasted URL used to land in the saved `options`; it is now the password or dropped (found by the Phase 8 audit).
Not done: `CloudIam`.

## Session options
`SessionOptions` per profile: statement/lock/idle-in-transaction timeouts, application-name suffix, extra `SET name = 'value'` (names validated, values always quoted), a startup script run statement by statement after the driver's own `SET`s (a failure fails the connection naming the script line), and a keep-alive ping while a session is idle and not in a transaction.
Order of precedence for `statement_timeout`: server < settings.toml < profile. Exports always run with `SET LOCAL statement_timeout = 0`. TCP keep-alives are always on (60 s idle). Not done: idle auto-disconnect.

## Proxies (`saveslot-net`)
SOCKS5 (RFC 1928/1929) and HTTP `CONNECT`, hand-written (~250 lines, no new dependency beyond `base64`). The target is sent **by name**, so the proxy resolves it. `Transport::{Direct, Socks5, HttpConnect}` is on the profile (address and user saved, the password in the keychain under an id derived from the profile id; on the profile it is a `#[serde(skip)] Option<Secret>`, printed redacted).
TLS runs *inside* the tunnel; cancel requests open their own tunnel (`cancel_query_raw`). Proxy failures are `ConnectErrorKind::Proxy` with the cause. Tested against in-process fake proxies (`saveslot-net` feature `testing`) with PostgreSQL and CockroachDB, including TLS and cancel. Not done: chaining proxies with SSH, system proxy detection.

## Transaction modes
`TxMode::{Auto, Manual, Smart}` (`saveslot-core::tx_mode`). `classify_statement` is conservative (unknown ⇒ may write; `VACUUM`, `CREATE DATABASE`, `… CONCURRENTLY` are `Other` and never wrapped because they refuse to run in a transaction). `begin_before` decides whether to send `BEGIN [ISOLATION LEVEL …]`; a property test checks that Manual and Smart never let a write auto-commit and Auto never begins.
Smart is the default for production-tagged profiles. Isolation levels follow the flavor (CockroachDB: `SERIALIZABLE`, `READ COMMITTED` when the cluster allows it). Savepoints are tracked from the SQL that *succeeded* (typed or from the buttons), so the list matches the server. The badge shows "Tx open 12s · 3 statements"; an idle-transaction warning appears after a configurable time (5 min).
Known limit: a `SELECT` of a function that writes is classified as a read. The idle warning is a notification without buttons.

## Console drafts
Every console's text and cursor are saved every 2 s (only when changed) and on quit/disconnect to `console_drafts`; closing a console on purpose deletes its draft; starting a workspace restores the profile's consoles. Tables, layout and active-tab restore are not done.

## Not done in this slice
SSH tunnels (`russh`, host-key handling, jump hosts), cloud IAM token providers, data source folders, the Services tool window and attaching a console to an existing session, the `TaskManager` and Background Tasks window (the Phase 7 export manager still serves exports), the `DockArea` shell, settings window with `toml_edit`, Fluent localization, `pg_service.conf` import, TLS client key passphrases/CRL/SNI override, certificate expiry warnings.
