# Phase 9: v0.2 "Connected": connectivity, sessions, IDE shell

| | |
|---|---|
| **Milestone** | v0.2.0 |
| **Depends on** | Phase 8 (v0.1.0-beta released) |
| **Unblocks** | Phase 10 |
| **Size** | L |
| **Roadmap refs** | [§6.6 Background tasks](../../roadmap-v1.md#66-background-task-system), [§6.7 Local storage](../../roadmap-v1.md#67-local-storage), [§6.8 Networking](../../roadmap-v1.md#68-networking), [§6.9 UI shell](../../roadmap-v1.md#69-ui-shell-from-workspace-to-ide), [§7.1 CN](../../roadmap-v1.md#71-connectivity-and-data-sources-cn), [§7.2 TX](../../roadmap-v1.md#72-sessions-and-transactions-tx) |
| **Feature IDs** | CN-1, CN-3–CN-12; TX-1–TX-6; RUN-6, RUN-8; WS-7; CU-1, CU-4 |

## Goal

SaveSlot reaches the databases people actually run: behind bastions, behind proxies, on managed clouds with IAM tokens. Sessions and transactions become explicit and controllable per console, as in DataGrip. Underneath, the app gains the three platform pieces every later milestone builds on: the **IDE shell** (dockable tool windows), the **background task system**, and the **local SQLite store**.

## In scope

- `saveslot-net`: SSH tunnels, SOCKS5/HTTP proxies, cloud IAM token providers
- Extended auth sources, TLS options, startup scripts, keep-alive, session options
- Data source folders in the connection manager and explorer
- Transaction modes (Auto / Manual / Smart), isolation levels, savepoints, pending-transaction UX
- Services tool window with sessions; attach a console to a session
- `TaskManager` and the Background Tasks tool window; migrate export (Phase 7) onto it
- `saveslot.db` (SQLite) with migrations; history moves from `history.jsonl` to FTS5
- `DockArea` layout with tool windows and per-workspace persisted layout
- Session restore (tabs, consoles, unsaved console text)
- Settings UI; font and UI-scale settings; Fluent string externalization

## Out of scope

- Kerberos/GSSAPI (CN-16, post-1.0)
- Importing data sources from other tools (CN-15, Phase 17)
- Workspace-scoped data sources (CN-2, Phase 17)
- Search Everywhere (Phase 10 builds it on the object model)

## Work breakdown

### 9.1 Decisions and spikes (do first)

- [ ] **ADR: SSH library.** Confirm `russh` covers password, public key (RSA, ECDSA, Ed25519, encrypted keys), agent (Unix socket and Windows named pipe / Pageant), jump hosts, and keep-alive. Record the minimum version. Fallback: shelling out to the system `ssh -L` (documented, not default).
- [ ] **ADR: local store.** `rusqlite` with the `bundled` feature (FTS5 enabled), WAL mode, one connection per thread through a small pool. Record the migration framework (hand-rolled `user_version` migrations are enough).
- [ ] **Spike S10: `DockArea`.** GPUI Kit `DockArea` with left/right/bottom docks, tab groups inside docks, drag to re-dock, floating panels, hide/show by action, and serialization of the layout. Write up any gap and its fallback (fixed `h_resizable`/`v_resizable` splits with toggles).
- [ ] **Spike S11: cloud tokens.** Generate an AWS RDS IAM auth token with `aws-sigv4` + `aws-config` (or a minimal signer if the SDK weight is unacceptable), a GCP token via Application Default Credentials, and an Azure Entra token via the Azure identity chain. Measure binary-size cost; put each provider behind a Cargo feature that is on in release builds.
- [ ] **ADR: localization.** Fluent (`fluent-bundle`) with an `en-US` bundle; a `t!("key")` macro in `saveslot-app`; CI check that every key used exists.

### 9.2 Networking (`saveslot-net`)

- [ ] `Transport` enum on `ConnectionProfile`: `Direct | Ssh(SshConfig) | Proxy(ProxyConfig)`; SSH and proxy can chain (proxy to reach the bastion).
- [ ] `SshConfig { hops: Vec<SshHop { host, port, user, auth: SshAuth }>, keep_alive, local_bind: Loopback }`. `SshAuth = Password | KeyFile { path, passphrase_in_keychain } | Agent`.
- [ ] Read `~/.ssh/config` for `Host` aliases (`HostName`, `User`, `Port`, `IdentityFile`, `ProxyJump`). Unsupported directives are listed in the UI, not silently ignored.
- [ ] **Host-key verification:** read `~/.ssh/known_hosts` (hashed and plain). Unknown host → dialog with key type and SHA256 fingerprint → on accept, append to SaveSlot's own `known_hosts` file (never modify the user's). Changed key → hard failure with a clear explanation.
- [ ] `TunnelManager` (on `DriverRuntime`): one tunnel per `(profile, hop chain)`, reference-counted by sessions, local listener on `127.0.0.1:0`, torn down when the last session closes. Tunnel death → sessions flip to `Broken` (design §6.3) with cause "SSH tunnel closed".
- [ ] Proxies: SOCKS5 (with optional auth) and HTTP CONNECT. System proxy detection on all three OSes is a stretch; manual configuration is required.
- [ ] `TokenProvider` trait: `async fn token(&self, target) -> Result<Secret, AuthError>` with expiry. Implementations: `AwsRdsIam`, `GcpCloudSqlIam`, `AzureEntra`. Tokens cached until 1 minute before expiry; reconnect always asks the provider.
- [ ] Error classification extended: SSH auth failed, host key mismatch, bastion unreachable, proxy refused, token provider error (with the provider's message).

### 9.3 Auth, TLS, and session options (`saveslot-pg`, `saveslot-store`)

- [ ] `AuthSource` per profile: `Keychain` (v0.1), `AskEveryTime`, `RememberUntilRestart`, `PgPass` (honors `PGPASSFILE`), `EnvVar(name)`, `Command { program, args }` (stdout trimmed, used once, 10 s timeout, never logged), `CloudIam(provider)`.
- [ ] TLS: client cert + key (PEM, PKCS#8, encrypted keys with keychain passphrase), CRL file, explicit SNI override. The connection form shows certificate subject and expiry; < 30 days to expiry → warning.
- [ ] Startup script per profile (multi-statement, run after design §6.5 `SET`s; failure → connection fails with the script error and line).
- [ ] Session options: `statement_timeout`, `lock_timeout`, `idle_in_transaction_session_timeout`, `application_name` suffix, arbitrary `SET key = value` list.
- [ ] Keep-alive: TCP keep-alive on the socket + optional `SELECT 1` ping interval. Auto-disconnect after N minutes idle (sessions closed; reconnect on next use, never mid-transaction).
- [ ] Connection URL import/export now covers SSH (`saveslot+ssh://` is *not* invented; SSH settings export as a separate TOML snippet) and `pg_service.conf` import (all services listed with checkboxes).

### 9.4 Data source folders (CN-1)

- [ ] `folder: Option<String>` path on profiles (`"Prod/EU"`), nested folders, rename/move folders, per-folder color tag inherited by children unless overridden.
- [ ] Connection manager and explorer show the folder tree; drag to reorder and move.

### 9.5 Transactions and sessions (TX)

- [ ] `TxMode = Auto | Manual | Smart` per console. Manual: SaveSlot sends `BEGIN` before the first statement when none is open. Smart: auto-commit for statements the splitter classifies as reads; the first write/DDL opens a transaction and switches the console to Manual until commit/rollback. Smart is the default for production-tagged profiles.
- [ ] Isolation level picker; options come from the session's flavor (CRDB: `SERIALIZABLE`, `READ COMMITTED` when enabled on the cluster).
- [ ] Pending-transaction indicator: console tab badge, status bar segment "Tx open 12s · 3 statements", Commit (`Ctrl+Alt+Enter`) and Rollback actions in the toolbar.
- [ ] Savepoints: "Create savepoint" (named, auto-numbered default) and "Roll back to…" list.
- [ ] Idle-in-transaction warning after a configurable time (default 5 min): non-blocking notification with Commit/Rollback buttons.
- [ ] **Services tool window:** tree of data source → database → sessions (metadata, consoles, exports), each with state (`Idle`, `Busy 3.2s`, `In transaction`, `Broken`) and actions (Cancel, Close, Reconnect).
- [ ] Attach console to session: a console can use an existing session (shared transaction with another console) or a new one. Shared sessions show a link icon on all attached tabs.

### 9.6 Background task system (§6.6)

- [ ] `TaskManager` global; `TaskHandle { id, kind, title, progress: watch::Receiver<Progress { done, total: Option, unit, rate }>, cancel: CancelFlag, result: Shared<Task<Result<TaskOutput>>> }`.
- [ ] Tasks reserve sessions from the per-profile pool and release them on finish; pool exhaustion queues the task with status "Waiting for session".
- [ ] Background Tasks tool window: running, queued, finished (last 50); progress bar, rate, ETA, elapsed, Cancel, Show result, Show log.
- [ ] Status bar indicator with count and aggregate progress; notification on finish with a primary action.
- [ ] Quit with running tasks → dialog listing them: Cancel all and quit / Keep running.
- [ ] Port the Phase 7 streaming export to a task; the export dialog returns immediately.

### 9.7 Local store (`saveslot-store`, §6.7)

- [ ] `saveslot.db` with migrations (`user_version`). Tables: `history` (+ FTS5 index on SQL text), `task_log`, `console_drafts`, `kv` (small UI state). Later phases add their own tables through migrations.
- [ ] One-time import of `history.jsonl` → `history`; rename the file to `history.jsonl.imported`.
- [ ] Corruption handling: integrity check on startup (quick check); failure → move to `saveslot.db.corrupt-<ts>`, start fresh, notify.
- [ ] History panel (RUN-6): FTS search, filters (data source, database, outcome, date range), re-run, open in console, copy. Retention setting (count or days).

### 9.8 IDE shell (§6.9)

- [ ] Replace the fixed workspace layout with `DockArea`. Tool windows in v0.2: Database Explorer (existing sidebar), Services, History, Background Tasks, Output (moved from the Messages tab per RUN-3 groundwork).
- [ ] Tool-window strip on the left/right edges with icons; `Alt+1`… shortcuts; hide-all (`Ctrl+Shift+F12`).
- [ ] Layout persisted in `saveslot.db` (`kv`), restored on start; "Reset layout" action.
- [ ] **Session restore (WS-7):** open profiles, tabs (tables with filters/sorts, consoles with their unsaved text and caret), active tab, and layout are restored. Console text is saved every 2 s and on quit to `console_drafts`. Crash → same restore plus a notification.

### 9.9 Settings (CU-1, CU-4) and execution limits (RUN-8)

- [ ] Settings window: left category tree, right form, search box filtering by label and key, "Modified" filter, reset-to-default per field.
- [ ] Every key in `settings.toml` is reachable from the UI; the UI writes TOML preserving comments (use `toml_edit`).
- [ ] Editor font family/size, ligatures on/off, line height; UI scale (applied via GPUI rem size).
- [ ] Per-console limits: max rows, fetch size, statement timeout, overriding global defaults.

### 9.10 Localization groundwork

- [ ] Move every user-visible string in `saveslot-app` into `en-US.ftl`. CI lint: no string literals in `render` paths except through `t!` (allow-list for symbols and numbers).

## Acceptance criteria

1. Connect to PG and CRDB through a **two-hop** SSH chain (bastion → inner host) using agent auth; unknown host key prompts once; a changed key blocks the connection.
2. Connect to an Amazon RDS PostgreSQL instance with IAM auth (manual test, documented) and to a local PG through a SOCKS5 proxy (automated).
3. A password from `op read …` (or any command) connects and is never written to disk or logs (verified by grep over the config dir and logs).
4. Smart mode: `SELECT` runs auto-committed; `UPDATE` opens a transaction, the badge appears, and closing the console prompts Commit/Rollback.
5. Two consoles attached to one session see each other's uncommitted rows; a third on its own session does not.
6. A 5M-row export runs as a background task while the user browses tables and runs queries; cancel stops it within 1 s and removes the partial file (or keeps it, per a setting).
7. History of 100k entries searches in < 100 ms; the `history.jsonl` import is lossless.
8. Kill the app with `SIGKILL` mid-edit of a console → restart restores the console text, the tabs, and the layout.
9. Every v0.1 workflow (W1–W6) still meets its v0.1 budget.

## Testing

- Unit: `~/.ssh/config` parser, known_hosts matching (hashed hosts), `AuthSource` resolution, TxMode state machine (property test over random statement-class sequences), Fluent key lint.
- Integration: `dev/docker-compose.yml` gains an `sshd` bastion and an inner `sshd`, a SOCKS proxy (`dante` or `microsocks`), and a PG reachable only through them. Tests for tunnel reuse, tunnel death → `Broken`, and token refresh with a fake `TokenProvider`.
- Store: migration from an empty DB and from every previous schema version; corruption recovery with a truncated file.
- UI (GPUI harness): dock layout serialize/restore round trip; task manager with a fake long task; session restore from a recorded state.

## Risks

- **`DockArea` gaps** (S10): fall back to fixed splits with toggles; tool windows keep the same entity API so docking can come later without rewriting them.
- **Cloud SDK weight:** if AWS/GCP/Azure SDKs add too much size or build time, implement the three token flows with minimal signers behind features; document which credential sources are supported.
- **Windows SSH agent variety** (OpenSSH agent pipe vs Pageant): support the OpenSSH pipe in v0.2, Pageant as a follow-up if `russh` lacks it.

## Definition of done

Acceptance criteria pass on all three OSes; the integration matrix includes the SSH/proxy topology; `docs/user/connecting.md` covers SSH, proxies, IAM, and auth sources; `docs/user/transactions.md` explains the three modes; roadmap §7.1/§7.2 tables are updated if any item moved.
