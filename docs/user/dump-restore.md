# Dump and restore

Back up a PostgreSQL database with `pg_dump` and restore it with `pg_restore` or `psql`, or a MySQL or MariaDB database with its own programs. SaveSlot runs the tools for you with the connection's settings, or backs up and restores a SQLite file. The run happens in the background and its output shows live in **Background tasks**.

## Where

- **Schema tree → right-click a database → Back up (dump)…** or **Restore…**
- **Schema tree → right-click a schema → Dump schema…** (PostgreSQL, MySQL, MariaDB) starts with that schema selected. On MySQL and MariaDB a schema is a database.

CockroachDB is not supported: `pg_dump` cannot read its catalogs. Use CockroachDB's own `BACKUP` and `RESTORE` statements in the SQL editor.

## The PostgreSQL client tools

SaveSlot does not include `pg_dump`, `pg_restore` or `psql`. Install the PostgreSQL client tools with Postgres.app, Homebrew (`brew install libpq`), the EDB installer on Windows, or your Linux packages (`postgresql-client`). SaveSlot looks for them in this order:

1. the folder set in **Settings → Advanced → PostgreSQL client tools folder**;
2. the folders on your `PATH`;
3. the usual install places: Postgres.app, Homebrew, `C:\Program Files\PostgreSQL\*\bin`, `/usr/lib/postgresql/*/bin` and `/usr/pgsql-*/bin`.

It asks each copy found for its version and uses the newest one whose major version is at least the server's (`pg_dump` reads older servers, never newer ones). The dialog names the tool and its version. If every copy is older than the server, the dialog warns you, and the run starts only after you tick **Run it anyway**.

## Back up (pg_dump)

- **File:** where to write. The file must not already exist. For the directory format, name a folder that does not exist yet.
- **Format:**
  - **Custom** is compressed, and lets you restore only some items later. This is the default.
  - **Plain SQL** is a script that `psql` can run.
  - **Directory** can dump several tables at once (**Jobs**).
  - **Tar.**
- **Schemas** and **Tables** limit what is dumped; **Leave out** excludes. Separate several with commas. Patterns such as `sales.audit_*` work as in `pg_dump`.
- **Content:** everything, the structure only, or the data only.
- **No owner** (on by default) and **No privileges** leave out `ALTER … OWNER` and `GRANT`, so the dump restores as any user.
- **Compression:** 0–9. Not available for tar.
- **Extra arguments** go to `pg_dump` as typed. Quote values that contain spaces. Host, port, user, database and password come from the connection and cannot be given here.

## Restore (pg_restore or psql)

Choose the file or folder. SaveSlot recognises a `pg_dump` archive (custom, directory or tar) and lists its contents: tables, their data, indexes, constraints, functions and so on. Untick what you don't want; **All** and **None** select or clear everything. A plain SQL file runs with `psql`, which stops at the first error.

### Restoring into PostgreSQL 15 or 16 with newer tools

`pg_restore` and `pg_dump` 17 and newer write a setting (`transaction_timeout`) that older servers reject. For a server older than 17, SaveSlot has `pg_restore` write the restore as SQL and runs it with `psql`, leaving that setting out. The dialog says so and shows both tools. **Single transaction** still restores everything or nothing. **Jobs** (parallel restore) is not available: clear the box. You need `psql` installed, which comes with the PostgreSQL client tools.

- **Into database:** the database to restore into, on this connection's server.
- **Clean** drops each object before creating it again, and must be confirmed. **If exists** avoids errors for objects that are not there yet.
- **Single transaction** (on by default) restores everything or nothing. It cannot be combined with **Jobs**.
- **Content**, **No owner**, **No privileges** and **Extra arguments** work as for a dump.

A read-only connection refuses to restore. On a connection tagged **Production** you must confirm first.

## MySQL and MariaDB

SaveSlot does not include the programs. Install `mysqldump` and `mysql` for a MySQL server, or `mariadb-dump` and `mariadb` for a MariaDB one. It looks in **Settings → Advanced → MySQL and MariaDB client tools folder**, then on your `PATH`, then in the usual install places, and uses the newest copy at least as new as the server (with a warning, as above, when there is none).

**Back up** writes a SQL file.

- **Database**, **Tables** and **Leave out tables** choose what is dumped (table names, separated by commas).
- **Content:** everything, the structure only, or the data only.
- **Single transaction** (on by default) gives a consistent copy of transactional (InnoDB) tables without locking them.
- **Routines**, **Triggers** and **Events** include stored code (on by default). Your account needs the privilege to read each.
- **Extra arguments** go to the program as typed, in their long form (`--skip-comments`). The connection, the password and the file cannot be given here.

**Restore** sends a SQL file to `mysql` or `mariadb`, into the database you name. It stops at the first error. Each structure change is committed at once, so a failed or cancelled restore can leave part of the file applied. A dump replaces the tables it holds, so you must confirm. The client's own commands in the file (such as `\!`) are not run.

The password goes into a temporary option file that only you can read, deleted when the program exits. SaveSlot tells the program to read that file only, so your `~/.my.cnf` and saved login paths are not used. TLS settings are passed on; "verify CA" also checks the server's name on MariaDB, and "verify full" cannot be used through a proxy.

## SQLite

- **Back up** writes a copy of the database file using SQLite's online backup. The copy is consistent even while other programs write to the database.
- **Restore** copies every table of a backup into this database in one transaction:
  - each table in the backup replaces the rows of the table with the same name, and is created if it is missing;
  - the backup's missing indexes, views and triggers are added;
  - tables that exist only in this database are left alone.

  You must confirm before it runs. If anything fails, nothing is changed.

## How it runs and what you see

The run is a background task. **Background tasks → Log** shows the tool's output as it runs. `pg_dump` and `pg_restore` run with `--verbose`, so you can follow along object by object. **Cancel** stops the tool. When it ends, a notification says whether it succeeded. A failure includes the tool's exit code and last message, and the full log stays in Background tasks.

## Passwords and connection settings

The password is never put on the tool's command line or in its environment, where other users of the computer could read it. SaveSlot writes it to a temporary password file that only you can read (`PGPASSFILE`) and deletes the file when the tool exits.

The connection's TLS settings are passed on: SSL mode, CA certificate, and client certificate and key. A connection through a SOCKS5 or HTTP proxy works too: SaveSlot forwards the tool's connection through the proxy, and TLS still checks the server's real name.
