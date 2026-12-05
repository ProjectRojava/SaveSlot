# Phase 1: Connection Management

| | |
|---|---|
| **Depends on** | Phase 0 |
| **Unblocks** | Phase 2 |
| **Size** | L |
| **Design refs** | [§6.2–6.5 Runtime and sessions](../../design.md#62-bridging-gpui-and-tokio), [§12 Persistence, secrets and security](../../design.md#12-persistence-secrets-and-security), [§13 Errors](../../design.md#13-error-handling-and-logging) |

## Status: Complete (see caveats)

Implemented 2026-12-03 (ADR-005, `docs/user/connections.md`). Verified locally against PostgreSQL 18.7 and CockroachDB v26.4.0
(plain, TLS PostgreSQL with the dev CA, secure CockroachDB with client certificates): `cargo fmt`, `clippy -D warnings`,
`cargo test --workspace` (21 driver integration tests, 16 app/UI tests) and the dependency-rule script all pass.

Acceptance criteria: 1 ✓ (both flavors, version detected), 2 ✓ (`verify-full` with dev CA on PG, client cert on CRDB, wrong CA →
`TlsVerify`), 3 ✓ (`AuthFailed`, `Refused`, `DatabaseNotFound`, plus `Dns`/`Timeout`), 4 ✓ (store test + UI test grep the file;
keychain round trip works), 5 ✓ (`25006` on both), 6 ✓ in effect (backend killed → banner state + Reconnect in a UI test), 7 ✓.

**Caveats / not verified:**
- The UI was never looked at: the app launches and the views render in GPUI's test harness, but no screenshot was possible on this machine.
- Acceptance 6 was tested by terminating the backend, not by stopping the container.
- Keychain behaviour on macOS/Windows, and Linux without Secret Service, is untested. The first CI run (all three OSes and the PG × CRDB matrix with
  TLS fixtures) has not happened, so "integration tests green in CI" is pending.
- Read-only mode is a session default, not a security boundary (documented).

## Goal

A user can create, save, test, and open connections to PostgreSQL and CockroachDB, locally or in the cloud, with TLS. Passwords are stored in the OS keychain. When a connection is open, the app holds a live session actor and knows which server flavor and version it is talking to.

## In scope

- `saveslot-store`: config files, keychain, atomic writes, schema versioning
- `saveslot-pg`: connect, TLS, session init, flavor detection, session actor, cancel token
- Connection manager screen (list, form, URL paste, test, connect)
- Connection error classification and messages
- Read-only profiles and environment color tags
- Multiple databases per profile (database switcher stub)

## Out of scope

- SSH tunnels, proxies, IAM/cloud auth, `.pgpass` / `pg_service.conf` import (post-0.1; note in the backlog)
- Schema browsing (Phase 2)

## Work breakdown

### 1.1 Profile model

- [x] `ConnectionProfile` fields: `id: Uuid`, `name`, `color: EnvTag { None, Dev, Staging, Prod, Custom(rgb) }`, `host`, `port` (default 5432 / 26257 hint), `database`, `user`, `auth: PasswordAuth | CertAuth | None`, `tls: TlsConfig { mode, ca_path, client_cert, client_key }`, `read_only: bool`, `connect_timeout`, `options: BTreeMap<String,String>` (e.g. `cluster=` for CRDB Serverless routing), `expected_flavor: Option<ServerFlavor>` (informational).
- [x] Validation: non-empty name/host/user, port range, and file paths exist when TLS mode requires them.
- [x] URL parse and format (`postgres://` and `postgresql://`, including `sslmode`, `sslrootcert`, `options`). Unit-tested with CRDB Cloud-style URLs.

### 1.2 Store (`saveslot-store`)

- [x] `ProjectDirs` resolution, with an override via `SAVESLOT_CONFIG_DIR` for tests.
- [x] `connections.toml` load/save with `version = 1`, atomic write (temp + rename + fsync), and a backup of the previous file (`connections.toml.bak`).
- [x] A corrupt file results in a notice + the file renamed to `.corrupt-<ts>` + an empty list. Never crash.
- [x] `SecretStore` trait with a `KeyringSecretStore` implementation (service = ADR-001 name, account = profile UUID) and a `MemorySecretStore` used as a fallback and in tests.
- [x] Startup keychain availability probe. If unavailable, the UI shows "Passwords will not be saved" in the form. *Verified against Secret Service on Linux; the no-keychain fallback is exercised only through the in-memory store.*
- [x] `Secret` newtype: zeroize on drop, redacted `Debug`/`Display`.

### 1.3 Driver connect (`saveslot-pg`)

- [x] Build `tokio_postgres::Config` from the profile + secret.
- [x] TLS via rustls with the following modes:
  - `disable` → `NoTls`
  - `prefer` → try TLS, fall back to plain (only if the server refuses TLS, never on a verification error)
  - `require` → TLS, no verification (dangerous; the UI warns)
  - `verify-ca` → verify the chain, skip the hostname
  - `verify-full` → verify the chain + hostname (the default for non-localhost)
  - A custom CA file is appended to the roots, or used exclusively in `verify-*` with an explicit CA.
  - Client cert + key (PEM) for CRDB cert auth.
- [x] Spawn the connection future, wire liveness into `watch::Sender<SessionState>`, and keep the `CancelToken`.
- [x] Session init `SET`s (design §6.5). Read-only enforcement: failure → connection error.
- [x] Detect the flavor and version with `SELECT version()`, `current_user`, `current_database()`, and `SHOW server_version` (PG) / `crdb_internal.node_build_info` or the version string (CRDB). Store them in `ServerInfo`.
- [x] Session actor + `SessionHandle` (design §6.3) with `Command::Ping` and `Command::Query` (simple, for now) and `Close`. Graceful shutdown on drop of the last handle.
- [x] Connect timeout (default 10 s) and a per-request timeout plumbing (not enforced by default).

### 1.4 Error classification

- [x] Map errors to `ConnectErrorKind`: `Dns`, `Refused`, `Timeout`, `TlsHandshake(cause)`, `TlsVerify(cause)`, `AuthFailed`, `DatabaseNotFound`, `TooManyConnections`, `ServerShuttingDown`, `Other`.
- [x] Human messages + hints. For example, `TlsVerify` → "The server certificate is not trusted. If you use CockroachDB Cloud, download the CA cert and set it under TLS → CA file."; `AuthFailed` against CRDB insecure → "insecure clusters do not accept passwords".
- [x] Unit tests for the mapping (using synthetic errors where possible) + integration tests for refused/auth/db-not-found.

### 1.5 Connection manager UI

- [x] `ConnectionManager` entity: a list of profiles (GPUI Kit `List` or a simple `DataTable` with a `ResultSetDelegate`-style delegate) showing the name, `user@host:port/db`, the env color chip, and a read-only `IconName` lock. Sort by last used. *Done as a plain scrolling list (not `List`/`DataTable`); the row context menu and double-click/Enter connect work.*
- [x] Actions (`actions!`): `NewConnection`, `EditConnection`, `DuplicateConnection`, `DeleteConnection` (with an `AlertDialog` confirmation; it also removes the keychain entry), `TestConnection`, and `Connect` (double-click / Enter). They are bound in the `ConnectionManager` key context and offered in a row `context_menu`.
- [x] Form in a dialog (`window.open_dialog`) or side panel, with three sections built from GPUI Kit form components: **General** (`Input` name, `Select` color, `Switch` read-only), **Server** (`Input`s for host, port, database, user; a masked password `Input` + `Checkbox` "save password"), and **TLS** (`Select` mode; file fields with a Browse button using GPUI's path prompt, or `rfd` as a fallback). *Done as a side panel. The custom RGB colour exists in the model but has no picker yet.*
- [x] "Paste URL" `Input` that fills the form, with the password moved to the password field.
- [x] **Test connection:** runs connect + init + version via `cx.spawn` → `SessionHandle`, then shows ✓ "CockroachDB v… · TLS verified · 120 ms" or a classified error with an expandable "details".
- [x] A connect in progress shows a `Spinner` + Cancel. Cancel drops the GPUI task and aborts the connect future on the driver runtime.
- [x] Password prompt dialog when there is no saved secret (with a "remember until quit" option). *The entry is always remembered until quit (no separate checkbox).*

### 1.6 Workspace bootstrap

- [x] On connect: create a `ProfileConnections` entity (owns the session handles for the profile), open the **metadata session** for the profile's default database, and switch to the `Workspace` view with the profile tab.
- [x] Status bar: flavor + version, user, database, session count, read-only badge, env color tint.
- [x] Database switcher (`Select` in the toolbar), populated in Phase 2. Here it shows only the current DB.
- [x] Disconnect: closes all sessions for the profile, with a confirmation if any session is busy (later phases add the "open transaction" check).
- [x] Liveness: `ProfileConnections` watches each session's `watch::Receiver<SessionState>` from a `cx.spawn` loop and emits a `ConnectionLost` event. The workspace shows a banner "Connection lost – Reconnect". Reconnect re-runs the bootstrap. *Tested by terminating the backend from a second session, not by stopping the container.*
- [x] `state.json` remembers the last used profiles (for the list sort).

## Acceptance criteria

1. Create a profile for local PG (no TLS) and local CRDB insecure. Both connect, and the status bar shows the correct flavor and version.
2. Connect to PG with `verify-full` using the dev self-signed CA, and to secure CRDB with client certs. Wrong CA → classified `TlsVerify` error.
3. Wrong password → `AuthFailed`; stopped server → `Refused`; bad DB name → `DatabaseNotFound`. Each has a readable message.
4. Restart the app and the profiles persist. The password comes from the keychain, and `connections.toml` contains no secrets (verified by a test that greps the file).
5. A read-only profile: `CREATE TABLE x()` through a debug query path fails with a read-only error on both PG and CRDB.
6. Killing the DB container while connected shows the "Connection lost" banner within a few seconds, and Reconnect works after a restart.
7. Pasting `postgresql://user:pw@host:26257/db?sslmode=verify-full&sslrootcert=/path/ca.crt` fills the form correctly.

## Testing

- Unit: URL parsing round-trips, profile validation, config load/save/migrate, corrupt-file handling, secret redaction.
- Integration (`saveslot-pg`): connect matrix {PG, CRDB} × {no TLS, verify-full, client cert (CRDB)}, read-only enforcement, error classification cases, flavor detection.
- Manual: keychain behavior on each OS (Linux with and without Secret Service).

## Risks

- **Linux Secret Service absent** (minimal WMs, WSL): covered by the memory fallback. Test it explicitly.
- **CRDB Serverless/Cloud routing options** (`options=--cluster=…`) — make sure `options` passes through unchanged and add a URL fixture for it.
- **rustls rejects certs** that libpq accepts (e.g. legacy CN-only certs): document this as a known limitation. Do not add an "accept invalid" toggle beyond `require`.

## Definition of done

The acceptance criteria pass, integration tests for connect are green in CI for every DB version in the matrix, and the user-facing connection docs stub exists in `docs/user/connections.md`.
