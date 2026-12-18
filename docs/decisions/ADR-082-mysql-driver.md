# ADR-082: MySQL and MariaDB driver crate (roadmap Q1)

- **Status:** Accepted by the owner on 2026-12-18 (the pick and the new dependency). Part of Phase 16a. Builds on ADR-003, ADR-017, ADR-018.

## Decision

Use **`mysql_async` 0.37.1**, pinned exactly, with `default-features = false` and the features `default-rustls-ring` and `client_ed25519`. It runs on the shared `DriverRuntime` (tokio) like `tokio-postgres`, and TLS goes through the same rustls and `ring` the project already ships.

`sqlx` (MySQL) was measured as the alternative and rejected. Evidence: [`spikes/mysql-driver/RESULTS.md`](../../spikes/mysql-driver/RESULTS.md), probes run against MySQL 8.4.13 and MariaDB 11.8.10 and their TLS-only twins.

## Why `mysql_async`

- It passes every criterion except a caller-supplied stream (below); `sqlx` also fails `LOAD DATA LOCAL INFILE` (no reader hook), MariaDB `ed25519` (no plugin) and `caching_sha2_password` without TLS (needs its `mysql-rsa` feature, which pulls the `rsa` crate).
- Text protocol: every probed type arrives as raw bytes (`Value::Bytes`): `BIT(64)`, `YEAR`, `SET`, `ENUM`, `JSON`, `DECIMAL(65,30)`, `BIGINT UNSIGNED`, `0000-00-00`, `TIME(3)` of -838:59:59, `BLOB`, 4-byte UTF-8. ADR-003 (values travel as text) holds without casting every column on the server.
- Streaming one million rows adds no measurable memory; the control that collects 300 000 rows adds 70 MB or more, so the probe can fail.
- Column origin (`org_table_str`, `org_name_str`) gives `TableDescription` what it needs (ADR-009).
- `KILL QUERY <connection id>` from a second connection ends `SELECT SLEEP(60)` in about 300 ms and leaves the connection usable.
- `with_danger_tls_hostname_override` lets a connection through a local forwarder verify the certificate against the real host name, keeping verify-full when a proxy is in the way.
- `sqlx` 0.9 refuses dynamic SQL unless every string is wrapped in `AssertSqlSafe`; a console runs only dynamic SQL.

## Gaps and their fallbacks

| Gap | Fallback |
|---|---|
| Neither driver accepts a caller-supplied stream, so `saveslot-net` proxies cannot hand over a connected socket. | A local forwarder on `127.0.0.1:0` that pipes through the proxy, as `saveslot-pg::tools` does for `pg_dump`; the TLS host name stays the real one through `with_danger_tls_hostname_override`. Tested in 16c with the SOCKS5 and HTTP test proxies. |
| `client_ed25519` pulls `curve25519-dalek` 4.1.3, which carries RUSTSEC-2026-0620 (wrong results on the AVX-512 backend: nightly with `--cfg`, or `target-cpu=native` on AVX-512 hardware). `mysql_common` requires `^4.1.3`, so it cannot be raised. | An entry in `deny.toml` with that reason, added with the dependency. Release builds use neither condition. If a release build ever sets `target-cpu=native`, the entry must be revisited. |
| `max_execution_time` (MySQL) applies to `SELECT` only. | The statement timeout for other statements is the client-side per-request timeout plus `KILL QUERY`; the conformance suite records the difference (16b). |
| `mysql_native_password` is off by default on MySQL 8.4. | The nightly matrix covers it on 8.0; the TLS tests on 8.4 use `caching_sha2_password`. |
| The probes did not cover the proxy forwarder, socket files and named pipes. | Proven in 16c with tests that name the driver call they use. |

## Where the driver lives

A new crate `saveslot-mysql` depends on `saveslot-core`, `saveslot-model`, `saveslot-net` and `mysql_async`, and has no GPUI. `saveslot-pg` depends on it and dispatches MySQL and MariaDB profiles to it the way it dispatches SQLite (ADR-018): a third actor kind behind the one `SessionHandle`, with engine-specific work as boxed jobs. Crate graph: `saveslot-pg → saveslot-mysql → saveslot-core, saveslot-model, saveslot-net`. `saveslot-app` never depends on it, and `scripts/check-deps.sh` and CLAUDE.md change with 16b.

The crate's public API (`Connection::connect`, `query`, `stream`, `kill_query`) names no `mysql_async` type, so the choice stays private to the crate and can be revisited without touching `saveslot-pg`.
