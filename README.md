<p align="center">
  <img src="packaging/icons/saveslot-anim-splash-auto.svg" alt="SaveSlot" width="280">
</p>

# SaveSlot

A fast, native database client for **PostgreSQL**, **CockroachDB**, **MySQL**, **MariaDB** and **SQLite**, built with Rust, [GPUI](https://www.gpui.rs) and GPUI Kit.

> **Beta (v0.10.0).** Expect rough edges; please [report them](https://github.com/ProjectRojava/SaveSlot/issues/new?template=bug_report.yml). Builds are unsigned (see [Install](docs/user/install.md)).

## What it does

- **Connect** from a URL or a form; TLS from `disable` to `verify-full` with CA and client certificates; CockroachDB Cloud options; passwords in the OS keychain; read-only profiles; a PROD colour tag.
- **Browse** databases, schemas, tables, views, routines, triggers, types and sequences in a model-driven explorer with search (Ctrl+N, Ctrl+K); open a table as a paged grid that stays fast on millions of rows (server-side sort and filter); inspect long text, JSON and binary values.
- **Query** with a SQL editor that understands your SQL: completion, error underlines, hover info, go to declaration, a formatter (Ctrl/Cmd+Alt+L), query parameters, guard rails before risky statements on production, run statement / run all, cancel, transactions and history.
- **Edit** rows safely: changes are buffered, reviewed as exact SQL, applied in one transaction with conflict detection, and retried on CockroachDB serialization failures. Ambiguous commits are never retried.
- **Connect your way:** passwords from `~/.pgpass`, an environment variable or a command (for example a password manager's CLI); SOCKS5 and HTTP proxies; per-connection timeouts, startup script and keep-alive.
- **Control transactions:** Auto-commit, Manual or Smart mode per console (Smart by default for PROD), isolation levels, savepoints, and consoles that come back after a crash.
- **Understand** tables: columns, keys, indexes, constraints, partitions and generated DDL.
- **Change your schema** with the SQL in view before anything runs: create and modify tables and other objects, edit functions and triggers, drop with a list of what depends on it, compare schemas and build migration scripts, generate SQL, and draw ER diagrams ([schema tools](docs/user/schema-tools.md)).
- **Work with files:** open a folder as a workspace with your SQL scripts, shared settings, run configurations, local history and read-only Git status ([workspaces](docs/user/workspaces.md)).
- **Import and copy** data from files or between servers, dump and restore, and generate test data ([importing](docs/user/importing.md)).
- **Bring what you have:** import connections from DBeaver, DataGrip and Beekeeper Studio, without their passwords ([coming from another tool](docs/user/coming-from-another-tool.md)); open a folder of `CREATE` statements as a data source and compare it with a database ([DDL folders](docs/user/schema-tools.md#ddl-folders)).
- **Make it yours:** keymaps in the style of DataGrip and VS Code, shortcuts you change by pressing the keys, high-contrast and own themes, your own SQL colours, external tools, and your whole setup in one file for another computer ([customization](docs/user/customization.md)).
- **Step through PL/pgSQL:** record a run of a function, then go through it forwards and backwards with breakpoints and variables; nothing to install on the server, and everything the run did is undone ([record a run](docs/user/routines.md#record-a-run)).
- **Export** tables, query results or loaded rows to CSV, JSON or NDJSON without loading them into memory (a 10M-row export stayed within +4 MB in our measurement).

## Supported

| | |
|---|---|
| PostgreSQL | 15, 16, 17, 18, 19 (CI runs the driver tests on each) |
| CockroachDB | latest (v26.4) and the previous major (v26.3) in CI |
| MySQL | 8.0, 8.4 and 9; 8.4 on every pull request ([what works](docs/user/mysql-mariadb.md)) |
| MariaDB | 10.11, 11.8 and 12.3; 11.8 on every pull request |
| SQLite | files opened through the bundled SQLite (see [docs/user/sqlite.md](docs/user/sqlite.md)) |
| Linux | x86_64 and aarch64; needs a working **Vulkan** driver |
| macOS | 15 or newer; Apple Silicon and Intel |
| Windows | 10 or newer, x86_64 |

Managed services (CockroachDB Cloud, Amazon RDS, Google Cloud SQL, Azure, Neon, Supabase) have **not** been verified yet. Connection poolers in transaction mode (PgBouncer) are not supported.

## Install

Download from the [Releases](https://github.com/ProjectRojava/SaveSlot/releases) page, verify against `SHA256SUMS`, and follow [docs/user/install.md](docs/user/install.md) (it covers the macOS Gatekeeper and Windows SmartScreen warnings for unsigned builds).

## Quick start

1. Start SaveSlot, press **New connection**, paste a URL such as `postgresql://user:pass@host:5432/dbname`, **Test**, **Save**.
2. Double-click the connection. Expand the tree on the left and double-click a table.
3. Press **Ctrl/Cmd+T** for a query tab, **Ctrl/Cmd+Enter** to run the statement under the cursor.
4. Press **F1** to see every keyboard shortcut.

More: [coming from another tool](docs/user/coming-from-another-tool.md) · [the window](docs/user/interface.md) · [keymaps, external tools and moving your settings](docs/user/customization.md) · [connections](docs/user/connections.md) · [schema browser](docs/user/schema-browser.md) · [search & navigation](docs/user/search-and-navigation.md) · [workspaces and files](docs/user/workspaces.md) · [MySQL and MariaDB](docs/user/mysql-mariadb.md) · [data viewer](docs/user/data-viewer.md) · [SQL editor](docs/user/sql-editor.md) · [table structure](docs/user/table-structure.md) · [schema tools](docs/user/schema-tools.md) · [editing data](docs/user/editing-data.md) · [exporting](docs/user/exporting.md) · [importing](docs/user/importing.md) · [copying tables](docs/user/copying.md) · [dump & restore](docs/user/dump-restore.md) · [run a SQL file](docs/user/run-sql-file.md) · [search data](docs/user/data-search.md) · [test data](docs/user/test-data.md) · [extractors](docs/user/extractors.md) · [settings & shortcuts](docs/user/settings.md) · [troubleshooting](docs/user/troubleshooting.md)

## Known limitations (beta)

Unsigned builds · jumping far into a huge table is slow, as is paging through views and tables without a key · no SSH tunnels, no built-in cloud IAM authentication (AWS RDS, Google Cloud SQL, Azure: generate the token with the provider's CLI and use the **Command** password source) · PostgreSQL tables without a primary key or a NOT NULL unique key are read-only · generated PostgreSQL DDL leaves out triggers, rules, policies, grants and ownership · some VMs and remote desktops lack Vulkan and will not start.

**Accessibility: not verified.** The interface scales (Settings → Interface size) and the main flows have keyboard shortcuts, and the two high-contrast themes are tested for their contrast. Screen-reader support (VoiceOver, Narrator/NVDA, Orca) and focus order have not been checked on any platform.

## Build from source

Three steps on every OS: **1.** install Rust, **2.** install the system libraries GPUI needs, **3.** clone and run.

### 1. Install Rust (1.100 or newer)

Install [rustup](https://rustup.rs), the Rust toolchain manager. The repo's `rust-toolchain.toml` then picks the stable toolchain with `rustfmt` and `clippy` automatically.

```bash
# Linux and macOS
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

On Windows, download and run `rustup-init.exe` from <https://rustup.rs>. Then open a **new** terminal and check:

```bash
rustc --version    # must be 1.100 or newer; if older, run: rustup update stable
```

### 2. Install system libraries

**Ubuntu / Debian**

```bash
sudo apt-get update
sudo apt-get install -y build-essential pkg-config libfontconfig-dev libfreetype-dev \
  libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev libx11-xcb-dev libxcb1-dev libxcb-xkb-dev \
  libvulkan-dev libssl-dev libasound2-dev libdbus-1-dev mesa-vulkan-drivers
```

**Fedora** (package names are the closest equivalents; not verified in CI)

```bash
sudo dnf install -y gcc gcc-c++ make pkgconf-pkg-config fontconfig-devel freetype-devel \
  wayland-devel libxkbcommon-devel libxkbcommon-x11-devel libxcb-devel vulkan-loader-devel \
  openssl-devel alsa-lib-devel dbus-devel mesa-vulkan-drivers
```

**Arch** (not verified in CI)

```bash
sudo pacman -S --needed base-devel pkgconf fontconfig freetype2 wayland libxkbcommon \
  libxkbcommon-x11 libxcb vulkan-icd-loader openssl alsa-lib dbus vulkan-mesa-layers
```

On Linux you also need a working Vulkan driver (`vulkaninfo` should list a GPU). If linking fails with `unable to find library -lxkbcommon-x11`, see the workaround in [CONTRIBUTING.md](CONTRIBUTING.md#linux-build-dependencies-gpui).

**macOS 15 or newer** (Apple Silicon or Intel)

```bash
xcode-select --install
```

**Windows 10 or newer**

1. Install [Visual Studio Build Tools](https://visualstudio.microsoft.com/downloads/) with the **Desktop development with C++** workload (the MSVC toolchain and a Windows SDK).
2. Install [CMake](https://cmake.org/download/) and make sure `cmake` is on your `PATH` (`cmake --version` works in a new terminal).
3. Use PowerShell or the "x64 Native Tools Command Prompt"; the commands below are the same.

### 3. Get the code and run it

```bash
git clone https://github.com/ProjectRojava/SaveSlot.git
cd SaveSlot
cargo run -p saveslot-app --release     # first build downloads and compiles dependencies; it takes several minutes
```

Drop `--release` for faster compiles while developing (the app is slower). Add `-- --verbose` for debug logs, or set `SAVESLOT_LOG` (for example `SAVESLOT_LOG=debug`) to choose the log filter. To build the binary without running it:

```bash
cargo build -p saveslot-app --release   # result: target/release/saveslot (saveslot.exe on Windows)
```

### Command-line cheat sheet

| Task | Command |
|---|---|
| Run the app | `cargo run -p saveslot-app` |
| Format | `cargo fmt --all` |
| Lint (warnings are errors) | `cargo clippy --workspace --all-targets -- -D warnings` |
| Run all tests | `cargo test --workspace` |
| Run one crate's tests | `cargo test -p saveslot-core` |
| Check dependency rules | `./scripts/check-deps.sh` |
| Licenses and advisories | `cargo install cargo-deny && cargo deny check` |
| Package for this OS | `./scripts/package.sh` |

Tests that need a database **skip themselves** when their environment variable is unset, so `cargo test --workspace` works without any server, but then it does not exercise the driver.

### Optional: local test databases

You need [Docker](https://docs.docker.com/get-docker/) with Compose. A PostgreSQL 15+ and a CockroachDB server are started with the repo's compose file; use only these throwaway servers for tests, never a real database.

```bash
docker compose -f dev/docker-compose.yml up -d --wait
export SAVESLOT_TEST_PG_URL=postgresql://saveslot:saveslot@localhost:54320/saveslot
export SAVESLOT_TEST_CRDB_URL='postgresql://root@localhost:26258/defaultdb?sslmode=disable'
cargo test --workspace
docker compose -f dev/docker-compose.yml down -v     # stop and delete the data
```

On Windows PowerShell set the variables with `$env:SAVESLOT_TEST_PG_URL = "postgresql://saveslot:saveslot@localhost:54320/saveslot"` (and likewise for `SAVESLOT_TEST_CRDB_URL`).

With [`just`](https://github.com/casey/just) and `psql` installed there are shortcuts: `just db-up`, `just db-seed` (sample data), `just test-int` (tests with all URLs set), `just db-up-secure` (adds the TLS servers; see `dev/certs/README.md`), `just db-down`.

More detail on the architecture, checks before a PR and releases is in [CONTRIBUTING.md](CONTRIBUTING.md).

### Manual testing with realistic data

A seeded PostgreSQL container holds a small synthetic online shop. Start it:

```bash
docker compose -f dev/docker-compose.yml --profile seeded up -d --wait postgres-seeded
```

In SaveSlot, make a new PostgreSQL connection with these settings, or use the URL `postgresql://saveslot:saveslot@localhost:54323/shopdb`:

| Field | Value |
|---|---|
| Host | `localhost` |
| Port | `54323` |
| Database | `shopdb` |
| User | `saveslot` |
| Password | `saveslot` |
| TLS | off |

Some things to try:

- **Drop preview:** right-click `shop.product` and choose **Drop…** to see what depends on it. The preview changes nothing until you confirm.
- **Big tables:** page, sort and filter `analytics.event` (1,000,000 rows).
- **Editing:** `shop.order_item` has a two-column key and can be edited; `legacy.import_rows` has no key and can't be.
- **Permissions:** connect as `seed_readonly` / `readonly`, then try opening anything in `hr`.

To reseed (get the original data back after changing or dropping something), recreate the container. There is no separate seed step, because the data is built into the image:

```bash
docker compose -f dev/docker-compose.yml --profile seeded up -d --wait --force-recreate postgres-seeded
```

This takes a few seconds and discards every change made to that database. SaveSlot loses its connection while the server restarts, so click **Reconnect** afterwards.

If you have edited the seed scripts in `dev/seed/sql/`, add `--build` so the image is rebuilt too:

```bash
docker compose -f dev/docker-compose.yml --profile seeded up -d --wait --build --force-recreate postgres-seeded
```

The passwords are public, so keep this container on localhost and never put real data in it. What is in the data, and the automated tests that use it, are described in [dev/seed](dev/seed/README.md).

## Documentation

[Design document](docs/design.md) · [phase plans](docs/phases/) · [architecture decisions](docs/decisions/) · [changelog](CHANGELOG.md) · [security policy](SECURITY.md) · [third-party notices](THIRD-PARTY-NOTICES.md)

## License

[AGPL-3.0-only](LICENSE). Icons are [Lucide](https://lucide.dev) (ISC) and [Pixelarticons](https://github.com/halfmage/pixelarticons) (MIT); see the third-party notices.
