# Phase 0: Foundations

| | |
|---|---|
| **Depends on** | — |
| **Unblocks** | Phase 1 |
| **Size** | M |
| **Design refs** | [§5 Architecture](../../design.md#5-architecture), [§5.4 Why GPUI](../../design.md#54-why-gpui--gpui-kit), [§6 Runtime](../../design.md#6-runtime-and-concurrency-model), [§15 Testing](../../design.md#15-testing-strategy), [§17 Risks](../../design.md#17-risks-and-open-questions) |

## Status: Complete (3 items carried forward; S5 closed in Phase 1)

Implemented 2026-12-03. Verified locally on Ubuntu/Wayland with Rust 1.100.1, PostgreSQL 18.7 and CockroachDB v26.4.0:
`cargo fmt`, `cargo clippy -D warnings`, `cargo test --workspace` (incl. DB integration and the GPUI test-harness example), the
dependency-rule script, a forced-panic crash file plus next-launch handling, and spikes S1–S4, S6, S7. Decisions are in
[`docs/decisions/`](../../decisions/) (ADR-001..004, `spikes.md`).

**Carried forward (unchecked below):**
1. ~~S5 TLS~~ closed in Phase 1.
2. **S8 editor** visual/performance checks → start of Phase 4.
3. **S9 platforms** (macOS, Windows, X11, software Vulkan) and acceptance criterion 2 on all three OSes: workflows are written
   but have not run. The "CI badge green on `main`" part of the definition of done is pending the first push.
4. The shell window was launched and ran without crashing, but its appearance (icons, layout, notification, theme toggle) was not
   inspected visually; the theme toggle and screen switching are covered by the GPUI test-harness tests.

Phase 1 may start: S6 and S7, the two gates, passed.

## Goal

Replace the iced counter demo with a structured, tested, CI-backed workspace and an empty but real **GPUI + GPUI Kit** application shell. Resolve the technical unknowns that would otherwise force a redesign later: the exact GPUI Kit version and the gaps in its `DataTable`, the GPUI ↔ tokio bridge, `tokio-postgres` text/streaming APIs, and CockroachDB compatibility of the basics.

## In scope

- Cargo workspace restructure; remove `iced` and the unused `fonts/icons.ttf`
- Tooling: rustfmt, clippy, CI, test databases
- App shell: window with `Root`, theme, icons, actions/keymap, screen switching, notifications
- Driver runtime bridge (tokio runtime owned by `saveslot-pg`)
- Logging and panic handling
- Technical spikes with written outcomes
- Product naming decision (Q1)

## Out of scope

- Any real database UI (Phase 1+)
- Packaging (Phase 8)

## Work breakdown

### 0.1 Decisions (do first, record in `docs/decisions/`)

- [x] **ADR-001 Product name and binary name.** Choose between "SaveSlot", "Rojava SaveSlot", and the existing crate name `rojava-db-client`. Fix the binary name, config dir name, keychain service name, and window title.
- [x] **ADR-002 UI framework: GPUI + GPUI Kit.** Record the decision and reasoning from [design §5.4](../../design.md#54-why-gpui--gpui-kit), plus:
  - The exact crate to depend on. GPUI Kit's docs say to use the single `gpui-kit` crate, which re-exports GPUI; the older `gpui-component` crate name is still published. Confirm which is current and don't mix them.
  - The exact versions pinned (`gpui-kit = "=x.y.z"`) and the GPUI snapshot it pulls in (`gpui-pre`). Use crates.io, not git, unless a needed fix is only on git.
  - Cargo features: `tree-sitter-sql` for the editor, the default assets feature for Lucide icons, and `test-support` as a dev-dependency feature.
  - The S6/S7 spike outcomes below.
  - **The upgrade policy:** at most one GPUI Kit upgrade per phase, in its own PR.
- [x] **ADR-003 Value transport.** Record the outcome of spikes S1–S3 (simple-query text vs. cursor + FETCH).
- [x] **ADR-004 MSRV, edition, platform floor.** Keep edition 2024. Set `rust-version` to what GPUI Kit's locked dependency graph needs (its docs say Rust 1.92+). Record the minimum OS versions: macOS 15+, Windows 10+, Linux with Wayland/X11 and Vulkan.

### 0.2 Workspace restructure

- [x] Convert the root `Cargo.toml` to `[workspace]` with `resolver = "3"` and `[workspace.package]` / `[workspace.dependencies]` for shared versions.
- [x] Create the crates `saveslot-core`, `saveslot-pg`, `saveslot-store`, and `saveslot-app` (layout in [design §5.1](../../design.md#51-workspace-layout)).
- [x] Remove the `iced` dependency and the counter demo in `src/main.rs`. Delete `fonts/icons.ttf` (replaced by GPUI Kit's Lucide icons).
- [x] Add `rust-toolchain.toml` (pinned stable ≥ MSRV), `rustfmt.toml`, and `[workspace.lints]` (`clippy::all = warn`, `unsafe_code = forbid`).
- [x] Dependency rule: only `saveslot-app` depends on GPUI / GPUI Kit. `saveslot-app` may use `tokio::sync` channel types but not the tokio runtime (design §6.2). Enforce with `cargo deny` bans or a CI grep.
- [x] Add `.idea/` to `.gitignore` (currently untracked noise).

### 0.3 Core skeleton (`saveslot-core`)

- [x] `model.rs`: `ConnectionProfile`, `ServerFlavor { Postgres, Cockroach }`, `ServerInfo`, `ObjectRef { database, schema, name }`, `ColumnMeta`, `Cell` (text stored as `Arc<str>`), `ResultSet` (types only, documented).
- [x] `error.rs`: `DbError` with SQLSTATE fields (design §8.3), a `ConnectErrorKind` classification enum, and `CoreError`.
- [x] `driver.rs`: `Driver` / `Session` trait signatures (design §7.1). Use `async fn` in traits if the dyn-compatibility story works for us, else `async-trait`. Returned futures must be executor-agnostic (design §6.2).
- [x] `sql::quote_ident` + unit tests (embedded quotes, unicode, empty string rejected).

### 0.4 Driver runtime (`saveslot-pg`)

- [x] `DriverRuntime`: builds a multi-thread tokio runtime (2 worker threads, named `saveslot-db-*`), and exposes `spawn` plus `shutdown(timeout)`.
- [x] A minimal `SessionHandle` stub whose methods `send` on a `tokio::sync::mpsc` channel and await a `tokio::sync::oneshot`. Use it in spike S7.

### 0.5 App shell (`saveslot-app`)

- [x] `main.rs`: create the GPUI `Application` with GPUI Kit's assets (`with_assets(...)`), initialize GPUI Kit, set the `AppState` global (settings placeholder + `DriverRuntime`), bind keys, and open the main window wrapped in **`Root`** (required for dialogs and notifications).
- [x] `actions.rs`: an `actions!(saveslot, [Quit, NewConnection, ToggleTheme, ...])` skeleton. `keymap.rs` registers per-platform `KeyBinding`s with key contexts (`Workspace`, `ConnectionManager`).
- [x] Two views, switched by the root entity: `ConnectionManager` (placeholder list) and `Workspace` (placeholder layout: `Sidebar` + `h_resizable` main area + tab bar + status bar).
- [x] Theme: light and dark via GPUI Kit `Theme`. Check whether GPUI exposes the OS appearance and follow it if so; otherwise default to light with a toggle. Define the environment-tag colors (none/dev/staging/prod) as theme-aware constants.
- [x] Icons: an `Icon::new(IconName::…)` usage for each icon SaveSlot needs (database, schema, table, view, key, play, stop, refresh, plus, trash, lock). Document any missing ones and add custom SVGs through the app's `AssetSource`.
- [x] Notifications: a thin `notify(cx, Notice { severity, title, body, details })` helper over `window.push_notification`, with auto-dismiss for info and sticky errors.
- [x] Demonstrate the async pattern from design §6.1: an entity stores `Option<Task<()>>`, `cx.spawn` awaits a fake `SessionHandle` call, the entity updates via `WeakEntity`, and a superseded task is dropped.
- [x] Remember the window size and position in `state.json` (stubbed store).

### 0.6 Observability

- [x] `tracing` + `tracing-subscriber` (env filter `SAVESLOT_LOG`) + `tracing-appender` rolling daily file in the data dir.
- [x] `--verbose` CLI flag (no CLI parser crate needed; plain `std::env::args`).
- [x] Panic hook: log the panic plus backtrace, write `crash-<ts>.txt`, and show a notice on the next launch.

### 0.7 Technical spikes (throwaway code under `spikes/`, outcome written up)

- [x] **S1 text values:** with `tokio-postgres`, run `simple_query` on a table with diverse types (int, numeric, float8, bool, text, bytea, timestamptz, interval, jsonb, uuid, int[], inet, tsrange) against PG **and** CRDB. Confirm that text output is stable after the session `SET`s in design §6.5.
- [x] **S2 column origin:** confirm `prepare()` returns column type OIDs and (if available) table OID / column number. Note the minimum `tokio-postgres` version.
- [x] **S3 bounded fetch:** confirm a way to stop after N rows of an arbitrary user `SELECT` without buffering everything. Candidates: streaming raw simple query + cancel, or `BEGIN; DECLARE c NO SCROLL CURSOR FOR …; FETCH n FROM c`. Test on both PG and CRDB.
- [x] **S4 cancel:** `CancelToken::cancel_query` against PG and CRDB for `SELECT pg_sleep(30)`. Also confirm the CRDB `CANCEL QUERY` fallback via `crdb_internal.cluster_queries` / `SHOW QUERIES`.
- [x] **S5 TLS:** connect with rustls to (a) local PG with a self-signed CA in `verify-full`, and (b) a local secure CRDB node with client certs. *Done in Phase 1: `crates/saveslot-pg/tests/connect_matrix.rs`, ADR-005.*
- [x] **S6 `DataTable` fitness (go/no-go for the grid).** A GPUI Kit `DataTable` with a delegate over synthetic data, measured in a release build:
  - 100k rows × 30 columns: scroll frame time (target 60 fps), memory, and how `render_td` cost scales.
  - **150 columns:** are columns virtualized, or does horizontal scrolling slow down?
  - Custom header content (column name + dimmed type name + PK icon): is there a header-render hook, or only a column title?
  - Selection: cell mode, keyboard navigation, and whether rectangular multi-cell range selection exists or can be built in the delegate.
  - `visible_rows_changed` / `load_more` behave well enough to drive on-demand paging with placeholder rows.
  - An inline `Input` inside a cell (needed for Phase 6 editing): focus, Enter/Esc/Tab handling.
  - Write up each gap with the chosen fallback (design §9.3).
- [x] **S7 runtime bridge.** From a GPUI `cx.spawn`, await a `SessionHandle` call served by an actor on `DriverRuntime` that runs a real query against PG. Also verify:
  - Dropping the GPUI task mid-request doesn't panic or leak the actor.
  - Cancel works from the UI thread.
  - App quit shuts down the runtime within 2 s.
  - No "no reactor running" panics anywhere.
- [ ] **S8 editor.** A GPUI Kit `Editor` with `.language("sql")` and the `tree-sitter-sql` feature on a 5k-line SQL file. Check the highlighting quality on Postgres-specific syntax (`$$` bodies, `::casts`, `E''` strings) and CockroachDB syntax. Check that the API can set line decorations (for the current statement and error underline) and move the cursor programmatically (go to error). **Partial:** API assessed, visual/perf checks carried to the start of Phase 4 (see `docs/decisions/spikes.md`).
- [ ] **S9 platforms.** Run the shell on macOS 15, Windows 11, Ubuntu 24.04 (Wayland and X11), and a Linux VM without GPU passthrough (does the Vulkan software fallback, e.g. lavapipe, work?). Record the results in ADR-004. **Partial:** Linux/Wayland only. macOS 15, Windows 11, X11 and no-GPU Vulkan are unverified until CI and manual runs.

### 0.8 Test infrastructure

- [x] `dev/docker-compose.yml` with `postgres` (current latest major), and `cockroach` (`start-single-node --insecure`) plus an optional secure CRDB profile with generated certs (`dev/certs/README.md` explains generation).
- [x] `dev/fixtures/00_types.sql`, `01_no_pk.sql`, `02_partitioned.sql`, `03_views.sql`, and `crdb/…` variants where syntax differs. Seed rows include NULLs, empty strings, unicode, very long text, and large bytea.
- [x] `just` or `cargo xtask` commands: `db-up`, `db-down`, `db-seed`, `test-int`.
- [x] Integration test harness in `saveslot-pg/tests/common/mod.rs`: reads `SAVESLOT_TEST_PG_URL` / `SAVESLOT_TEST_CRDB_URL` and skips with a clear message if unset.
- [x] One example UI test using GPUI's test harness (`TestAppContext`; GPUI Kit `test-support` feature) that dispatches `ToggleTheme` and asserts the result. This proves the harness works in CI.

### 0.9 CI (GitHub Actions)

- [x] `ci.yml`: fmt check, clippy `-D warnings`, and unit tests on ubuntu, macos, and windows.
- [x] `integration.yml`: Linux only. A service-container matrix of PG majors × CRDB versions runs `cargo test -p saveslot-pg -- --include-ignored` (or a feature flag).
- [ ] Cache with `Swatinem/rust-cache`. GPUI is a large build, so check that the cache keeps CI under ~15 min. Cache is configured; the <15 min check needs the first CI run.
- [x] Install GPUI's Linux build dependencies in CI (per GPUI Kit's installation docs: fontconfig, Wayland, xkbcommon-x11, x11-xcb, Vulkan loader, and others) and document them in `CONTRIBUTING.md`. Windows runners need the MSVC toolchain and CMake on `PATH`.

## Acceptance criteria

1. `cargo run -p saveslot-app` opens a GPUI window titled per ADR-001, shows the placeholder connection manager with Lucide icons, switches to the placeholder workspace, toggles light/dark via an action and its shortcut, and shows a test notification.
2. `cargo test --workspace` passes on all three OSes in CI, including the GPUI test-harness example.
3. `docker compose -f dev/docker-compose.yml up` + `db-seed` gives both databases with fixtures, and an example integration test (`select 1`) passes against both.
4. Spikes S1–S9 have written outcomes, and ADR-001 through ADR-004 are merged. **S6 and S7 must pass (or have accepted fallbacks) before Phase 1 starts.**
5. The `iced` dependency and `fonts/icons.ttf` are gone. `saveslot-core`, `saveslot-pg`, and `saveslot-store` have no GPUI dependency.
6. A forced panic produces a crash file and a notice on the next start.

## Risks

- **Spike results contradict the design:** update `design.md` §7.2 / §8.2 / §9.3 in the same PR as the ADR. Do not start Phase 1 on an unresolved transport, grid, or runtime-bridge decision.
- **S6 fails badly** (e.g. `DataTable` can't handle 100k rows smoothly and the gaps can't be worked around): fall back to a custom grid element on GPUI's virtual list primitives. That's still within GPUI, but it moves Phase 3 back to size XL. Re-plan before continuing.
- **GPUI Kit's weekly releases** break the shell mid-phase: stay on the pinned version until the phase ends.

## Definition of done

The acceptance criteria are met, `design.md` is updated with the spike outcomes, and the CI badge is green on `main`.
