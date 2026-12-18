# ADR-082 driver spike: `mysql_async` 0.37.1 vs `sqlx` 0.9.1 (MySQL)

Run with `spikes/mysql-driver/run.sh mysql_async` and `run.sh sqlx` against MySQL 8.4.13 and
MariaDB 11.8.10 (`dev/docker-compose.yml`), plus their TLS-only twins, on 2026-12-18. Raw output:
the probes print `PASS|FAIL|GAP|SKIP|INFO <server> <criterion> <detail>`.

| Criterion (ADR-082) | `mysql_async` | `sqlx` |
|---|---|---|
| Text protocol, arbitrary types | **PASS.** `query_iter` returns every column of the type table (`BIT(64)`, `YEAR`, `SET`, `ENUM`, `JSON`, `DECIMAL(65,30)`, `BIGINT UNSIGNED`, zero date, `TIME(3)` of -838:59:59, `BLOB`, 4-byte UTF-8) as raw bytes (`Value::Bytes`) | **PASS** with `raw_sql` (text protocol) and `try_get_unchecked::<Vec<u8>>` per column; the default `query` API uses prepared statements and decodes by type |
| Column origin (table, column) | **PASS.** `org_table_str()`, `org_name_str()`, plus the alias in `name_str()` | **PASS.** `ColumnOrigin::Table { table, name }`; the table comes schema-qualified (`saveslot.phase16_spike_types`) |
| Streaming 1 M rows, bounded memory | **PASS.** +0 MB peak while streaming; control: collecting 300 k rows added +70 MB (MySQL) and +73 MB (MariaDB) | **PASS.** +0 MB; control +86 MB and +36 MB |
| `KILL QUERY` from a side connection | **PASS.** Returns in about 300 ms, connection usable afterwards (MySQL returns normally from `SLEEP`; MariaDB raises 1317) | **PASS.** Same |
| TLS through rustls | **PASS.** `SslOpts::with_root_certs`; wrong CA and wrong host name rejected on both servers; **`with_danger_tls_hostname_override`** verifies against the real name when connecting through a local forwarder | **PASS.** `ssl_mode(VerifyIdentity)` + `ssl_ca`; both rejections work; no host-name override seen |
| `caching_sha2_password` without TLS | **PASS** (MySQL 8.4) | **FAIL** without the `mysql-rsa` feature, which pulls the `rsa` crate; with TLS it works |
| `mysql_native_password` | **PASS** on MariaDB. On MySQL 8.4 the plugin is disabled by default (the matrix tests it on 8.0) | not proven: the probe user lacked a grant on MariaDB, and 8.4 has the plugin off |
| MariaDB `ed25519` | **PASS** with the `client_ed25519` feature | **GAP.** "unknown authentication plugin: client_ed25519" |
| Multiple result sets | **PASS** (`collect()` per set) | **PASS** (`fetch_many`) |
| `LOAD DATA LOCAL INFILE` from a reader | **PASS.** `Conn::set_infile_handler` takes a stream; 2 rows loaded on both servers | **GAP.** No hook; the server's file request cannot be answered |
| Caller-supplied stream (proxy) | **GAP.** Only host, port or socket path; the endpoint type is crate-private | **GAP.** Same |
| Runs on the caller's tokio runtime | **PASS** | **PASS** |

## Other findings

- **Dependencies (`cargo deny`, the project's `deny.toml`).** The `sqlx` tree has no advisory. The `mysql_async` tree has one, **RUSTSEC-2026-0620** on `curve25519-dalek` 4.1.3, which comes in only through the `client_ed25519` feature (`mysql_common` requires `^4.1.3`, so it cannot be updated). It affects only builds with an AVX-512 backend (nightly with a `--cfg`, or `target-cpu=native` on AVX-512 hardware). Release builds use neither; adding the dependency needs a `deny.toml` ignore with that reason. (The licence failure `cargo deny` printed is the spike crate's own missing licence field.)
- **API friction.** `sqlx` 0.9 refuses dynamic SQL unless it is wrapped in `AssertSqlSafe`, which every console statement would need. `mysql_async` takes `&str`.
- **Rustls provider.** Both ran on `ring` (`default-rustls-ring` / `tls-rustls-ring`), the provider the project already uses.
- **Probe limits.** Auth plugins were tried without TLS over TCP only; `mysql_native_password` on MySQL 8.0, the proxy forwarder and sockets are proven in Tasks 6 and 11. The 8.0, 9 and 10.11 servers were not run in this spike.
