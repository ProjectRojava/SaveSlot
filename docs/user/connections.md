# Connections

SaveSlot connects to **PostgreSQL** and **CockroachDB** (stub: expanded before the beta release), to **MySQL** and **MariaDB** (see [MySQL and MariaDB](#mysql-and-mariadb)), and opens
**SQLite** files: see [SQLite files](sqlite.md). And **DuckDB**: see [DuckDB files](#duckdb-files). It also opens a folder of `.sql` files that describe a database: see [DDL folders](#ddl-folders).

## Creating a connection

1. **New connection** (Ctrl+N, or ⌘N on macOS) opens the form in a dialog. Pick what you connect to: **Server** (PostgreSQL or CockroachDB; which one is detected when you connect), **MySQL** (MySQL or MariaDB, detected the same way), **SQLite file** (see [SQLite files](sqlite.md)), **DuckDB file** (see [DuckDB files](#duckdb-files)) or **DDL folder** (see [DDL folders](#ddl-folders)).
2. For a server, paste a `postgresql://` URL into the box under the *Server* / *SQLite file* switch and every field fills at once (a URL you type is applied when you press Enter);
   the password moves to the password field and is never kept in the URL or the config file. A URL with no password makes a connection that signs in without one: connecting does not ask. If the server does want a password, type it in the password field, or choose **Ask every time** under **Password from**. The URL then takes the box's place, coloured by part (user, password, host, port, database, TLS settings), with the password shown as dots; each field it filled has a dot in the same colour beside its label until you change that field, and the *Security* tab's dot takes the TLS colour when the URL set TLS. The **×** beside it gives you an empty box to paste another URL. A URL for this machine (`localhost`, `*.localhost`, `127.0.0.1` or `::1`) sets the environment to *Dev* if you have not picked one; change it under *Organise* if that is wrong. Or fill in the fields yourself:
   the **Connection** tab has the host and port, database and user, where the password comes from, and how the connection is organised (folder, environment, read-only).
   The **Name** is optional: an unnamed connection is named after its host (or its file).
3. The other tabs hold what most connections never change: **Security** (TLS mode, CA certificate, client certificate and key), **Proxy** (SOCKS5 or HTTP CONNECT) and **Session** (timeouts, keep-alive, application name, extra settings, startup script).
   A dot on a tab means it holds settings that differ from the defaults.
4. **Test connection** connects, runs the session setup and reports e.g. `CockroachDB v26.4.0 · TLS verified · 120 ms`,
   or a classified error with its details. The result and any validation error show at the bottom of the dialog, whichever tab is open.
5. **Save connection** stores the profile in `connections.toml` (no secrets) and the password in your system keychain, then selects it in the list.
   Without a keychain (some Linux setups) the form says *passwords will not be saved*; you are asked at connect time instead.

**Edit** (Ctrl+E, or the button in the panel) opens the same dialog filled in; a blank password field keeps the saved password.
Esc, **Cancel**, the close button or a click outside closes the dialog. If you changed something, SaveSlot asks first: **Keep editing** returns to the form, **Discard** throws the changes away.

**Delete** (the Delete key, the button in the panel or the right-click menu) asks for confirmation, naming the connection and its address or file. The connection and its saved password are removed from SaveSlot; the database itself is not touched.

Double-click a row (or press Enter, or **Connect** in the panel beside the list) to connect. The panel also shows the connection's settings, the server it reached last time and when; see [Interface](interface.md#connections). Right-click for Edit, Duplicate, Copy connection string and Delete. **Duplicate** opens *New connection* prefilled from the selected one (named “… (copy)”, with its saved password) so you can make a variant, for example another database or user on the same server.

A connection list never holds two entries for the same target: the same user on the same host, port, database and route, or the same database file. Two databases in memory are not the same one. Saving one (new, copied or edited) that matches another is refused with a message naming the existing connection; change the address or user, or edit the existing one instead. Name, folder, environment and session settings do not make a connection different. *Copy connection string* (also a button in the panel) copies a `postgresql://` URL with `<password>` where the password goes; the saved password is never copied. It is not offered for database files. While SaveSlot connects, a bar above the list shows *Connecting to…* with signal bars filling beside the slots; **Cancel** or Esc stops the attempt.

## Importing connections from another tool

**Import…** (toolbar) brings over connections from **DBeaver**, **DataGrip** and **Beekeeper Studio**. SaveSlot looks in the usual places and lists what it finds. **Choose file…** reads a file from somewhere else: `data-sources.json` (DBeaver), `dataSources.xml` (DataGrip) or `app.db` (Beekeeper Studio). Nothing is saved before you press **Import**, and the files of the other tool are never changed.

Each row shows where the connection goes (and the proxy it goes through, if it has one), whether it can be imported, and what does not come along. Tick the ones you want. With a workspace open, choose whether to save them on this computer or in the workspace.

- **Passwords are not imported.** SaveSlot asks for each on the first connect.
- **DBeaver keeps user names encrypted together with the passwords,** so SaveSlot does not read them. Type them in the list, or type one and press **Use for all ticked**.
- **Connections with an SSH tunnel are not ticked at first.** SaveSlot has no SSH tunnels. Without one, the same address may be a different database, for example one on your own computer. The same goes for other tunnels, and for driver settings that connect in another way, such as a Cloud SQL socket factory.
- **DataGrip keeps SSH and TLS settings in a second file,** `dataSources.local.xml`, which is usually not in Git. If it is not beside the file you chose, SaveSlot cannot know these settings, says so and does not tick the connections.
- A connection you already have cannot be imported again. A name that is taken gets a number.
- TLS is never less strict than what SaveSlot reads in the files, including the driver properties. Where the other tool had it off, SaveSlot uses `prefer`.
- Folders, read-only and colours come along. DBeaver's type *Production* becomes the Prod environment and *Test* becomes Staging. DBeaver gives every connection the type *Development*, so SaveSlot leaves that out.
- Start-up SQL, shell commands, the user of a proxy and other driver parameters do not come along.

If something was left out, SaveSlot lists it after the import, and **Copy report** copies the list.

Only PostgreSQL, CockroachDB, TimescaleDB, MySQL, MariaDB and SQLite connections can be imported. Projects that DBeaver encrypts as a whole, and Beekeeper Studio's cloud workspaces, cannot.

## Folders

Group connections in folders. Type a path in the *Folder* field (`Prod/EU`; up to 8 levels), or right-click a connection → **Move to folder…**. The *Folder* field lists the folders you already have: typing narrows the list, Down shows them all, and the arrow button at the end of the field opens the full list for the mouse. A path that does not exist yet creates the folder.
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

## DuckDB files

Pick **DuckDB file**, then the file under **Database file** (**Browse…** or **New file…**), and how to open it:

- **Read and write**: the file must exist.
- **Read only**: nothing can be changed.
- **Create the file if missing**: makes a new, empty database if there is no file yet.
- **In memory**: no file. **The data is gone when you disconnect.**

A DuckDB file can be written by one program at a time. If another program has it open, SaveSlot says so and names that program; close it there and connect again. While SaveSlot has a file open, it refuses statements that read the file itself (such as `read_csv` on it), because that would let another program write to it.

You can edit the rows of a table that has a primary key, or a unique column that cannot be NULL. SaveSlot never downloads DuckDB extensions, so statements that need one that is not built in fail.

DuckDB support is new: designing tables, comparing schemas, importing data and explaining queries are not there yet.

## DDL folders

A DDL folder is a data source made of `.sql` files, such as the `CREATE TABLE` statements your team keeps in Git. There is no server. You can browse it, write SQL against it and compare it with a database, but nothing runs. For example:

```
shop/db/
  types.sql
  tables/
    customers.sql
    orders.sql
  views/
    open_orders.sql
```

To add it, choose **New connection**, then **DDL folder**:

- **Folder**: the folder with the files. Type a full path, or use **Choose…**. A leading `~` is your home folder. A path such as `db` or `./db` is refused.
- **Dialect**: the database the files are written for: PostgreSQL, CockroachDB, SQLite, MySQL or MariaDB.
- **Schema**: where names written without a schema belong. It starts as `public` (PostgreSQL, CockroachDB) or `main` (SQLite). MySQL and MariaDB have no such default, so you must fill it in.
- **Read first** (optional): files or subfolders inside the folder, one per line, read in that order. The rest are read in name order. In the example, write `types.sql` and `tables/`, because the tables use the types and the views use the tables. An entry that does not exist is listed as a problem.

If you leave **Name** empty, it is the folder's name. **Test connection** reads the folder and says what it found, for example "42 objects in 2 schemas, 3 statements not read". Then choose **Save connection**. In a workspace you can share it with your team: see [Workspaces](workspaces.md#sharing-a-ddl-folder).

What you can do once it is open is in [Schema tools](schema-tools.md#ddl-folders).

SaveSlot 0.10 writes `connections.toml` in a new form. If you go back to 0.9, it renames that file and starts with an empty list; the file is kept.

## Where things are stored

| What | Where |
|---|---|
| Profiles | `connections.toml` in the config directory (`SAVESLOT_CONFIG_DIR` overrides), previous version kept as `.bak` |
| Passwords | System keychain, service `dev.saveslot.SaveSlot`, account = profile id |
| Last used, last server seen, window state | `state.json` |
| Logs and crash reports | data directory (`logs/`, `crashes/`) |

A corrupt `connections.toml` is renamed `connections.toml.corrupt-<timestamp>` and SaveSlot starts with an empty list.

## Hiding schemas

A connection in `connections.toml` can list which schemas SaveSlot loads, with patterns where `*` matches any text and `?` one character (case does not matter). An *exclude* match always wins, and an empty *include* list admits every name. Other schemas are never read from the server, which keeps very large databases quick.

```toml
[connections.visibility.schemas]
include = ["app_*", "public"]
exclude = ["app_tmp_*"]
```

There is no settings screen for this: quit SaveSlot, edit the file, and start it again.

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

## MySQL and MariaDB

What the explorer shows for these servers, and what is not available yet, is on [MySQL and MariaDB](mysql-mariadb.md). Choose **MySQL** at the top of the form (it covers MariaDB too: the server says which it is when you connect). The port becomes 3306 if it was still the PostgreSQL default, and a pasted `mysql://` or `mariadb://` URL fills the form.

- **TLS.** `prefer` and `require` encrypt without checking the certificate; `verify-full` checks the chain and the host name against your CA file (or the built-in roots). There is no `verify-ca` for MySQL and MariaDB yet: the driver cannot check the chain without the name, so the mode is not offered. A client certificate and key are sent when both are set. *Test connection* says whether the link is encrypted and whether the certificate was verified.
- **Passwords over a link that is not encrypted.** If TLS is off and the server checks passwords with `caching_sha2_password` (MySQL 8 and later), SaveSlot refuses to send the password, because the key it would be encrypted with arrives over the same unprotected link. Turn TLS on, or set the option `mysql.allow_rsa_password_exchange` to `true` in the profile to accept that risk. A server with TLS turned on never meets this.
- **Password from `~/.my.cnf`.** The password source list has `~/.my.cnf`. SaveSlot reads `[client]`, `[mysql]` and `[mariadb]` (later sections win, `!include` and `!includedir` are followed) and uses the password only when the file's `user` and `host`, if it names them, are the ones in the connection. A file that other users can write to is refused. Other options in the file are not used; *Test connection* lists their names so nothing looks applied that is not.
- **Socket file.** The **Socket file** field connects through a Unix socket (or a Windows named pipe, which is untested) instead of the host and port. A socket is on this computer, so TLS and proxies do not apply.
- **Proxies** work as for PostgreSQL, and **Cancel** goes through them too. Accounts that use `mysql_native_password` or MariaDB's `ed25519` connect; an account that needs another authentication plugin fails with the plugin's name.
- **Session.** Only the statement timeout and the keep-alive interval apply; the lock timeout, application name, extra settings and startup script are PostgreSQL's.

## Session options

The **Session** section sets, for every connection opened from the profile: statement, lock and idle-in-transaction timeouts (seconds; 0 turns one off), a suffix for `application_name`, extra settings (`name = value`, one per line), a **startup script** and a keep-alive interval. A startup script that fails stops the connection and says which line of the script failed. Values here override the global statement timeout from Settings.
