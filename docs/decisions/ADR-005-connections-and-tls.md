# ADR-005: Connections, TLS and secrets (Phase 1)

- **Status:** Accepted

## Decisions

- **TLS stack:** `rustls` (`ring` provider) through our own small `MakeTlsConnect` (`saveslot-pg::tls`) instead of
  `tokio-postgres-rustls`, so we can (a) implement libpq's `verify-ca` (chain verified, host name ignored) and `require`
  (no verification) verifiers and (b) record whether a handshake really happened (`ServerInfo.tls`).
  An explicit CA file replaces the root store; otherwise native roots, falling back to bundled `webpki-roots`.
  *2026-12-27:* rustls 0.23.48 deprecates its `ring` provider, because it has no post-quantum key exchange. It stays for
  v0.10; the move to `aws-lc-rs` is a candidate for v0.11 (every library that uses rustls has to move at once). Only one
  backend may be built in: with two, rustls cannot choose, and a library that leaves the choice to it (`mysql_async`) panics on
  its first TLS connection. `ureq` 3.6 would have added the second one. `scripts/check-deps.sh` keeps it out.
- **`prefer`:** `tokio-postgres` `SslMode::Prefer` (try TLS, plain only when the server answers `N`). Handshake failures are errors.
- **Errors:** classified in `saveslot-pg::classify` from the error chain (`io::Error::get_ref` must be inspected explicitly because
  `io::Error::source()` skips the wrapped error), SQLSTATE `28P01/28000`, `3D000`, `53300`, `57P01-03`.
- **CockroachDB quirk:** connecting to a *non-existent database succeeds* on CRDB, so after connecting we check
  `pg_catalog.pg_database` and report `DatabaseNotFound`.
- **Read-only:** `SET default_transaction_read_only = on` after connect; failure aborts the connection. Not a security boundary
  (users can turn it off in-session); documented in `docs/user/connections.md`.
- **Flavor/version:** `select version(), current_user, current_database()`; PG version from `SHOW server_version`, CRDB from the
  `v…` token of `version()`.
- **Secrets:** `keyring` 4 (v1 API; zbus Secret Service on Linux), service `dev.saveslot.SaveSlot`, account = profile UUID. A startup
  write/read/delete probe decides between the keychain and an in-memory fallback; the form then warns. `Secret` zeroizes on drop and
  prints `<redacted>`.
- **Config:** `connections.toml` `version = 1`, atomic write (temp + fsync + rename) with `.bak`; a corrupt or newer file is quarantined
  as `.corrupt-<ts>`.
- **Cancel:** dropping the connect future aborts the connect task on the driver runtime (`AbortOnDrop`); the session actor stops when the
  last `SessionHandle` is dropped (verified by a test against the backend pid).
- **UI deviations from the plan:** the form is a side panel; the profile list is a plain scrolling list (not `List`/`DataTable`);
  the password prompt remembers the entry until quit without a separate checkbox; custom RGB colours exist in the model but have no picker yet.
