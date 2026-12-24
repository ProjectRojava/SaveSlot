# Phase 16b: The MySQL and MariaDB driver

| | |
|---|---|
| **Parent** | [Phase 16](phase-16-mysql-mariadb.md) §16.2 |
| **Depends on** | 16a (ADR-082, ADR-083, S23, test servers) |
| **Unblocks** | 16c, 16d, 16e, 16j |
| **Size** | L |
| **Status** | Implemented in the working tree, not committed and not marked complete. Done: `saveslot-mysql` (connect, run, bounded streaming, `KILL QUERY` cancel, read-only fail-closed, flavour from the server) behind `SessionHandle`, and the conformance suite on both flavours. Carried forward: warnings are not surfaced as notices and the stream `snapshot` is ignored (deferred minors); bulk load, applying edits and schema DDL return typed refusals until 16e, 16h and 16i; maintenance actions moved to 16k; many conformance files still skip MySQL with the phase that delivers what they wait for. |

## Goal

A MySQL or MariaDB profile connects, runs statements, streams results and cancels reliably through the same `SessionHandle` the app and the conformance suite already use. After this subphase the console works against both engines; the explorer, editing and tooling follow in later subphases.

## Work

- [ ] **Crate and wiring.** `saveslot-mysql` with the driver chosen in ADR-082; `saveslot-pg` dispatches MySQL and MariaDB profiles to it as it does SQLite profiles today (`session.rs`, the `Sqlite` command and canceller arms). CLAUDE.md's crate graph and `scripts/check-deps.sh` updated: `saveslot-mysql` → `saveslot-core`, `saveslot-model`, `saveslot-net`; no GPUI.
- [ ] **Profiles.** `mysql://` and `mariadb://` URLs (today `from_url` rejects them), default port 3306, the engine chosen in the connection form; the flavour is confirmed from the server's version string after connecting (as CockroachDB is detected today).
- [ ] **Session init**, all checked, the connection failing with a clear message if any cannot be set:
  - `SET NAMES utf8mb4`, `SET time_zone = '+00:00'` (timestamps shown per the app's time-zone setting, as for PostgreSQL).
  - `sql_mode`: the server's mode is kept and recorded in `ServerInfo` (ADR-083).
  - Read-only profiles: `SET SESSION TRANSACTION READ ONLY`.
  - Statement timeout: `max_execution_time` (MySQL, milliseconds, `SELECT` only; the gap is recorded) and `max_statement_time` (MariaDB, seconds).
- [ ] **Executing and streaming.** Text protocol, multiple result sets, row streaming with bounded memory; values decoded per the S23 decisions. Bounded reads stay `SELECT * FROM (<stmt>) AS saveslot_t LIMIT n+1`.
- [ ] **Cancel** (`SERVER_CANCEL`): `KILL QUERY <connection_id>` on a side connection, re-sent through `cancel_until_idle` until the session is idle. A cancel through a proxy uses the same route as the session.
- [ ] **Errors.** MySQL error number and SQLSTATE into `DbError`, with the message redacted like PostgreSQL's; positions from "near '…' at line N" mapped back to an offset in the statement (pure, in `saveslot-core`, property-tested on UTF-8).
- [ ] **Capabilities** per flavour and version (ADR-083), set from `ServerInfo` and nowhere else.
- [ ] **Conformance.** `saveslot-conformance::targets()` adds MySQL and MariaDB when their env vars are set; every existing test runs on them or states its skip reason where it happens.

## Tests

- Unit: URL parsing; error-position mapping (property test over UTF-8); capability sets per version.
- Integration on MySQL and MariaDB: session init on each supported version, including a read-only profile refusing a write before it starts; cancel of `SELECT SLEEP(60)` returns within a second; streaming a 1 M-row result stays within the memory bound; every S23 type round-trips through the text protocol.
- Conformance: the existing suite on both engines, skips recorded.

## Acceptance

Parent criterion 1 for the driver layer: the conformance suite's connection, execution, streaming and cancel tests pass on MySQL 8.0, 8.4, latest and MariaDB LTS, with every skip stated.

## Docs

`docs/user/connections.md`: MySQL and MariaDB profiles. `docs/user/mysql-mariadb.md` started (finished in 16k).
