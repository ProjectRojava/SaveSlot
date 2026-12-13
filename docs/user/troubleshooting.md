# Troubleshooting

Run SaveSlot from a terminal with `saveslot --verbose` to see what it logs; logs are also written to the log folder (Settings → Open log folder). `SAVESLOT_LOG=debug` sets the filter explicitly. The Windows release has no console, so a terminal shows nothing on its own: read the log folder, or pipe the output (`saveslot.exe --verbose 2>&1 | more`).

## The window does not open (Linux)

SaveSlot needs Vulkan. Check `vulkaninfo --summary`. Install the driver package for your GPU (`mesa-vulkan-drivers` for Intel/AMD, the vendor driver for NVIDIA). Virtual machines and remote desktops often have no Vulkan device; software rendering (`mesa-vulkan-drivers` with `lavapipe`) may work but is slow and has not been tested.

## "No system keychain found: passwords will not be saved"

No keychain was found. On Linux SaveSlot uses the Secret Service (GNOME Keyring, KWallet): install and unlock one. Until then SaveSlot asks for the password each time and keeps it in memory only for the session.

## TLS and connection errors

The connection failure dialog names the cause and shows the raw details.

- **Certificate verify failed / unknown CA:** with `verify-ca` or `verify-full` choose the CA file your server uses (CockroachDB Cloud: download its `ca.crt`). `verify-full` also checks the host name against the certificate.
- **The server does not support TLS:** use `prefer` or `disable` only for networks you trust. SaveSlot never downgrades silently: the status bar shows `TLS verified`, `TLS (not verified)` or `no TLS`.
- **Password authentication failed:** the message comes from the server; SaveSlot never prints your password.
- **CockroachDB Cloud:** use the `postgresql://user:password@host:26257/db?sslmode=verify-full&sslrootcert=/path/ca.crt&options=--cluster%3Dyour-cluster` URL from the console. The `options` value routes to your cluster.

## Connection poolers (PgBouncer, RDS Proxy)

Session-level settings (time zone, read-only mode) and the connections SaveSlot keeps open per database do not work through a pooler in *transaction* mode. Connect straight to the database, or use the pooler in *session* mode.

## Editing is disabled ("Read-only: …")

The banner gives the reason: no primary key or NOT NULL unique key, a view, or a read-only profile. Add a key to the table or edit through SQL.

If it says SaveSlot *could not read the table definition*, the server refused or failed the catalog queries that find the table's key; the server's message and SQLSTATE follow (a missing privilege on the catalog is the usual cause). The rows still show. Fix the cause, then click **Retry** on the banner.

## A change did not apply: "changed by someone else"

Another session changed that row after you loaded it. Nothing was written. Refresh, then redo the edit.

## An export failed or is slow

- *Failed* shows the server's message and SQLSTATE; the partial file is removed.
- On CockroachDB busy clusters, enable **Consistent snapshot** in the export dialog.
- A query whose `FROM` is a set-returning function (`select … from generate_series(…)`) is materialized by PostgreSQL before the first row, so progress stays at 0 for a while. Move the function into the select list.

## Reporting a problem

**Help → Report a bug** opens the issue form with your version and OS filled in. It attaches nothing else: add logs by hand after checking them for anything private.
