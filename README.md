# SaveSlot

A fast, native database client for **PostgreSQL** and **CockroachDB**, built with Rust, [GPUI](https://www.gpui.rs) and GPUI Kit.

> **Beta (v0.1.0-beta.1).** Expect rough edges; please [report them](https://github.com/ProjectRojava/SaveSlot/issues/new?template=bug_report.yml). Builds are unsigned (see [Install](docs/user/install.md)).

## What it does

- **Connect** from a URL or a form; TLS from `disable` to `verify-full` with CA and client certificates; CockroachDB Cloud options; passwords in the OS keychain; read-only profiles; a PROD colour tag.
- **Browse** databases, schemas, tables, views and materialized views; open a table as a paged grid that stays fast on millions of rows (server-side sort and filter); inspect long text, JSON and binary values.
- **Query** with a SQL editor (highlighting, run statement / run all, cancel, error positions, transactions, history).
- **Edit** rows safely: changes are buffered, reviewed as exact SQL, applied in one transaction with conflict detection, and retried on CockroachDB serialization failures. Ambiguous commits are never retried.
- **Connect your way:** passwords from `~/.pgpass`, an environment variable or a command (for example a password manager's CLI); SOCKS5 and HTTP proxies; per-connection timeouts, startup script and keep-alive.
- **Control transactions:** Auto-commit, Manual or Smart mode per console (Smart by default for PROD), isolation levels, savepoints, and consoles that come back after a crash.
- **Understand** tables: columns, keys, indexes, constraints, partitions and generated DDL.
- **Export** tables, query results or loaded rows to CSV, JSON or NDJSON without loading them into memory (a 10M-row export stayed within +4 MB in our measurement).

## Supported

| | |
|---|---|
| PostgreSQL | 15, 16, 17, 18 (CI runs the driver tests on each) |
| CockroachDB | latest (v26.4) and the previous major (v26.3) in CI |
| Linux | x86_64 and aarch64; needs a working **Vulkan** driver |
| macOS | 15 or newer; Apple Silicon and Intel |
| Windows | 10 or newer, x86_64 |

Managed services (CockroachDB Cloud, RDS, Cloud SQL, Neon, Supabase) have **not** been verified yet. Connection poolers in transaction mode (PgBouncer) are not supported.

## Install

Download from the [Releases](https://github.com/ProjectRojava/SaveSlot/releases) page, verify against `SHA256SUMS`, and follow [docs/user/install.md](docs/user/install.md) (it covers the macOS Gatekeeper and Windows SmartScreen warnings for unsigned builds).

## Quick start

1. Start SaveSlot, press **New connection**, paste a URL such as `postgresql://user:pass@host:5432/dbname`, **Test**, **Save**.
2. Double-click the connection. Expand the tree on the left and double-click a table.
3. Press **Ctrl/Cmd+T** for a query tab, **Ctrl/Cmd+Enter** to run the statement under the cursor.
4. Press **F1** to see every keyboard shortcut.

More: [connections](docs/user/connections.md) · [schema browser](docs/user/schema-browser.md) · [data viewer](docs/user/data-viewer.md) · [SQL editor](docs/user/sql-editor.md) · [table structure](docs/user/table-structure.md) · [editing data](docs/user/editing-data.md) · [exporting](docs/user/exporting.md) · [settings & shortcuts](docs/user/settings.md) · [troubleshooting](docs/user/troubleshooting.md)

## Known limitations (beta)

Unsigned builds · `OFFSET` paging is slow deep into huge tables · no editing of query results, no import, no schema editing, no SSH tunnels, no built-in cloud IAM authentication (AWS RDS, Google Cloud SQL, Azure: generate the token with the provider's CLI and use the **Command** password source) · PostgreSQL tables without a primary key or a NOT NULL unique key are read-only · PostgreSQL DDL reconstruction omits triggers, policies, grants and storage parameters · some VMs and remote desktops lack Vulkan and will not start.

**Accessibility: not verified.** The interface scales (Settings → Interface size) and the main flows have keyboard shortcuts, but screen-reader support (VoiceOver, Narrator/NVDA, Orca), focus order and contrast have not been checked on any platform.

## Build from source

See [CONTRIBUTING.md](CONTRIBUTING.md). In short: Rust 1.100+, the GPUI system libraries for your OS, then `cargo run -p saveslot-app`.

## Documentation

[Design document](docs/design.md) · [phase plans](docs/phases/) · [architecture decisions](docs/decisions/) · [changelog](CHANGELOG.md) · [security policy](SECURITY.md) · [third-party notices](THIRD-PARTY-NOTICES.md)

## License

[AGPL-3.0-only](LICENSE). Icons are [Lucide](https://lucide.dev) (ISC); see the third-party notices.
