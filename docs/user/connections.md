# Connections

SaveSlot connects to **PostgreSQL** and **CockroachDB** (stub: expanded before the beta release). It also opens
**SQLite** files: see [SQLite files](sqlite.md).

## Creating a connection

1. **New connection** opens the form. Paste a `postgresql://` URL into *Paste URL* and every field fills at once (a URL you type is applied when you press Enter);
   the password moves to the password field and is never kept in the URL or the config file.
2. **Test connection** connects, runs the session setup and reports e.g. `✓ CockroachDB v26.4.0 · TLS verified · 120 ms`,
   or a classified error with a *Details* expander.
3. **Save** stores the profile in `connections.toml` (no secrets) and the password in your system keychain.
   Without a keychain (some Linux setups) the form says *passwords will not be saved*; you are asked at connect time instead.

Double-click a row (or press Enter, or **Connect** in the panel beside the list) to connect. The panel also shows the connection's settings, the server it reached last time and when; see [Interface](interface.md#connections). Right-click for Edit, Duplicate and Delete. While SaveSlot connects, a bar above the list shows *Connecting to…* with the logo's cursor blinking; **Cancel** or Esc stops the attempt.

## Folders

Group connections in folders. Type a path in the *Folder* field (`Prod/EU`; up to 8 levels), or right-click a connection → **Move to folder…**.
**New folder** (toolbar) creates an empty folder; right-click a folder to rename it, delete it, or cycle its colour (none → Dev → Staging → Prod).
A connection without a colour of its own takes its folder's colour, including the production confirmations that go with it.
Deleting a folder moves its connections and sub-folders up one level; nothing is deleted. Click a folder to collapse it.

## TLS modes

| Mode | Behaviour |
|---|---|
| `disable` | No TLS |
| `prefer` | Use TLS if the server offers it, else plain. A certificate problem is **never** silently downgraded. Not verified |
| `require` | TLS, certificate not verified (the form warns) |
| `verify-ca` | Verify the certificate chain, ignore the host name |
| `verify-full` | Verify chain and host name. Use this for anything that is not localhost |

An explicit **CA file** is used exclusively for verification. A **client certificate + key** (PEM) enables certificate login
(CockroachDB). CockroachDB Cloud: download the cluster CA certificate and set it as the CA file; put
`options=--cluster%3D<name>` in the URL for Serverless routing (it is passed through unchanged).

SaveSlot uses rustls, which is stricter than libpq: certificates that only have a legacy CommonName (no SAN) are rejected.

## Read-only profiles

A read-only profile sets `default_transaction_read_only = on` for the session; if the server refuses, the connection fails.
This stops accidental writes, **but it is not a security boundary**: a user can still run `SET default_transaction_read_only = off`
or `BEGIN READ WRITE`. Use a database role without write privileges when that matters.

## Where things are stored

| What | Where |
|---|---|
| Profiles | `connections.toml` in the config directory (`SAVESLOT_CONFIG_DIR` overrides), previous version kept as `.bak` |
| Passwords | System keychain, service `dev.saveslot.SaveSlot`, account = profile id |
| Last used, last server seen, window state | `state.json` |
| Logs and crash reports | data directory (`logs/`, `crashes/`) |

A corrupt `connections.toml` is renamed `connections.toml.corrupt-<timestamp>` and SaveSlot starts with an empty list.

## Hiding databases and schemas

A profile in `connections.toml` can list which databases and schemas SaveSlot loads, with patterns where `*` matches any text and `?` one character (case does not matter). An *exclude* match always wins, and an empty *include* list admits every name. Excluded schemas are never read from the server, which keeps very large databases quick.

```toml
[connections.visibility.schemas]
include = ["app_*", "public"]
exclude = ["app_tmp_*"]

[connections.visibility.databases]
exclude = ["template*"]
```

There is no settings screen for this yet. The explorer that uses it arrives in a later release.

## Errors

| Error | Usual cause |
|---|---|
| Host not found | Typo, DNS or VPN |
| Connection refused | Server not running, wrong port |
| Connection timed out | Firewall, wrong host |
| TLS handshake failed | Server without TLS, or it needs a client certificate |
| Certificate not trusted | Wrong or missing CA file |
| Authentication failed | Wrong user/password. Insecure CockroachDB clusters take no password |
| Database not found | Wrong database name |
| Too many connections / Server is shutting down | Server limits or restart |

## Password sources

Under **Password from** you can choose where the password comes from instead of the keychain:

- **Ask every time**: a prompt at every connect; nothing is remembered.
- **Ask once per run**: asked once, remembered in memory until SaveSlot quits.
- **~/.pgpass**: the standard PostgreSQL password file (`PGPASSFILE` is honoured; `pgpass.conf` under `%APPDATA%\postgresql` on Windows). On Linux and macOS the file must not be readable by other users (`chmod 0600`), as with `psql`.
- **Environment variable**: the value of a variable you name.
- **Command**: a program that prints the password, for example `op read "op://Private/prod-db/password"`. It runs without a shell, must finish within 10 seconds and print one line. The command line is saved; **its output is never saved or logged**, and error messages never include it.

### Cloud IAM authentication

SaveSlot has no built-in AWS RDS, Google Cloud SQL or Azure token support in v0.1. You can still use IAM login: choose **Command** and let the provider's CLI print the short-lived token, for example

```
aws rds generate-db-auth-token --hostname mydb.abc123.eu-west-1.rds.amazonaws.com --port 5432 --username app_user --region eu-west-1
```

Set TLS to `verify-full` (RDS requires TLS for IAM login). The token is valid for about 15 minutes. SaveSlot runs the command once, when you connect, and reuses its output for the extra connections it opens (new tabs, reconnects). After the token has expired those are refused: disconnect and connect again to get a fresh one. Refreshing tokens automatically is not in v0.1.

## Connecting through a proxy

Under **Route** choose *SOCKS5 proxy* or *HTTP proxy (CONNECT)* and enter `host:port` (and optionally a user and password; the password is kept in the keychain). The database host is given to the proxy by name, so the proxy resolves it. TLS runs inside the tunnel, and **Cancel** works through the proxy too. SSH tunnels are not available yet.

## Session options

The **Session** section sets, for every connection opened from the profile: statement, lock and idle-in-transaction timeouts (seconds; 0 turns one off), a suffix for `application_name`, extra settings (`name = value`, one per line), a **startup script** and a keep-alive interval. A startup script that fails stops the connection and says which line of the script failed. Values here override the global statement timeout from Settings.
