# ADR-090: Which error to report when a host has several addresses

- **Status:** Accepted (v0.9).

## Context

A host name can resolve to several addresses; `localhost` is usually 127.0.0.1 and ::1. `tokio_postgres` tries each and returns the **last** error. With a server on IPv4 only (Colima forwards ports that way), a wrong password on 127.0.0.1 was followed by a refusal on ::1, and the user was told "connection refused". Missing databases and untrusted certificates were hidden the same way.

## Decision

1. `saveslot-pg::addresses` resolves the name and gives `tokio_postgres` one address at a time (`hostaddr`). The host name is still set, so certificate checks are unchanged.
2. **An error from a server that answered is never replaced by one that means no connection was made** (refused, timed out, host or network unreachable, address not available). Otherwise the last error is reported, as before.
3. **Every address is still tried**, also after a server answered with an error. `libpq` stops at a failed authentication, but SaveSlot connected to the second server in that case until now, and stopping would break those profiles.
4. Once a server has answered with an error, each later address gets at most half of the connect time that is left. Otherwise an address that never replies would run into the overall timeout, which would hide the answer again.

## Consequences

- A wrong password can still be sent once per address, as before.
- An address that never replies *before* a working one can still use up the whole connect timeout, as before.
- Unix socket paths and proxied connections do not go through this: there is one target, or the proxy resolves the name.
