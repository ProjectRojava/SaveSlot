# Phase 16c: Connection features

| | |
|---|---|
| **Parent** | [Phase 16](phase-16-mysql-mariadb.md) §16.2 |
| **Depends on** | 16b |
| **Unblocks** | — |
| **Size** | M |
| **Status** | Implemented in the working tree, not committed and not marked complete. Done: TLS (`prefer`, `require`, `verify-full`, client certificates), the refusal to send a password over an unencrypted link, SOCKS5 and HTTP proxies, socket files, `~/.my.cnf` (including `!include`), the MySQL choice in the connection form. Not done or not verified: `verify-ca` is refused until the driver can check a chain without the name; socket discovery from `my.cnf` and the optional RSA-exchange checkbox are not built; Windows named pipes are untested; the form was exercised by UI tests only, never seen in a real window. |

## Goal

MySQL and MariaDB connections reach the same places and with the same safety as PostgreSQL ones: through proxies, over verified TLS, through a local socket, and with credentials taken from the user's own client configuration.

## Work

- [ ] **Proxies.** SOCKS5 and HTTP `CONNECT` from `saveslot-net` carry MySQL sessions and the cancel side connection. SSH tunnels do not exist yet for any engine (`docs/user/connections.md`); when they land they cover MySQL through the same transport, with nothing MySQL-specific here.
- [ ] **TLS.** The existing `TlsMode`s mapped onto MySQL's TLS handshake through rustls: verify-full by default, the same CA and client-certificate settings, `TlsState` reported in `ServerInfo`. Weakening verification stays an explicit profile setting.
- [ ] **Auth plugins.** `caching_sha2_password` (including the RSA public-key exchange over a non-TLS connection, refused unless the user allows it), `mysql_native_password`, MariaDB `ed25519`. A plugin the driver lacks fails with its name in the message.
- [ ] **`~/.my.cnf` as an auth source.** The `[client]` (and `[mysql]`, `[mariadb]`) sections as a password source next to the keychain, as `.pgpass` is for PostgreSQL (`saveslot-core::pgpass`): pure parsing in `saveslot-core`, lookup in `saveslot-store::auth_source`. `!include`/`!includedir` followed with a depth limit; options SaveSlot does not use are ignored and listed in the connection test output.
- [ ] **Local connections.** Unix socket files (path in the profile, default discovered from `my.cnf`) and Windows named pipes. Socket connections are local-only and say so in the form.
- [ ] **Connection form.** Engine-specific fields shown by capability (`NETWORK`, `LOCAL_FILE`), not by engine.

## Tests

- Unit: `my.cnf` parsing (sections, quoting, `!include` cycles and depth, comments, unknown options), auth-source precedence.
- Integration: TLS on the TLS test servers (verify-full passes with the test CA, fails with a wrong host name); a session through the SOCKS5 test proxy including cancel; socket connection on Linux CI.
- UI: the form shows the socket field only where the capability allows it.

## Acceptance

A MySQL and a MariaDB profile connect with verify-full TLS, through a SOCKS5 proxy, and through a socket file; a profile with no stored password connects with the password from `~/.my.cnf`; no password appears in logs or test output.

## Docs

`docs/user/connections.md`: MySQL and MariaDB routes, TLS, sockets, `~/.my.cnf`.
