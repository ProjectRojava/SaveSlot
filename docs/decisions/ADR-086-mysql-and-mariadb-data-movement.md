# ADR-086: Moving data in and out of MySQL and MariaDB

- **Status:** Accepted for Phase 16i. Builds on ADR-049 (transfer pipeline), ADR-051 (client tools), ADR-082 (driver).

## Loading

- **`LOAD DATA LOCAL INFILE` only when the server has `local_infile` on** (`Capabilities::LOCAL_INFILE`), with a file handler installed for that one statement, so the server can never ask for any other file. Otherwise multi-row `INSERT`.
- **A silently adjusted value is a bad row.** The session is in strict mode, and a load whose warning count is not zero, or whose row count differs, is undone and redone row by row with `INSERT`.
- **Replacing a table** renames the old one aside (`_saveslot_old_<connection id>`) and renames it back when the load fails, because `CREATE`, `DROP` and `TRUNCATE` commit at once. It is refused when a foreign key references the table.
- **A table whose engine has no transactions** (MyISAM) is loaded row by row and cannot be emptied first; rows already loaded stay when a load is abandoned.

## Export and copy

- SQL exports and copies quote names by the target's dialect. Upserts use `ON DUPLICATE KEY UPDATE`, which matches **any** unique key, not only the chosen one; the file warns. MySQL's form needs 8.0.19 or newer.
- Zoned times copied from PostgreSQL or CockroachDB are written in UTC; MySQL `TIMESTAMP` copied out is marked `+00:00`.
- A long text or binary key column copied into MySQL or MariaDB becomes `varchar(768)` / `varbinary(3072)`, the longest InnoDB indexes.
- A SQL file with a structure change is refused in "single transaction" mode: the server would commit in the middle.

## Dump and restore

- **The server's own programs** (`mysqldump`/`mysql`, `mariadb-dump`/`mariadb`), found like `pg_dump`. A MariaDB build installed under MySQL's program names is left out for MySQL, since it takes other options.
- **The password goes into a temporary option file** (`0600`, in a `0700` folder of its own, deleted when the program ends), named by **`--defaults-file`**. The phase plan said `--defaults-extra-file`; the user's `~/.my.cnf` is read after that file and would replace the profile's password, so `--defaults-file` is used and no other option file is read. `MYSQL_TEST_LOGIN_FILE` points at nothing so a saved login path is not read either, and `MYSQL_PWD`, `MYSQL_HOST` and the like are not inherited. The cost: settings a user keeps in `~/.my.cnf` do not reach these runs.
- **TLS** follows the profile (`--ssl-mode` for MySQL; `--ssl`, `--ssl-verify-server-cert` for MariaDB). MariaDB has no "verify the CA only" switch, so "verify CA" also checks the name. "Verify full" through a proxy is refused: the programs would have to check `127.0.0.1`.
- **Extra arguments** that would name the account, the server, an option file or the result file are refused, in every spelling the programs accept (shortened, `--loose-`, underscores).
- **A dump** passes `--hex-blob`, and for MySQL `--set-gtid-purged=OFF --no-tablespaces`, which need privileges an ordinary account lacks.
- **A restore** sends the file to the client with `--binary-mode`, which turns off the client's own commands (`\!` runs a program). A dump file drops the tables it recreates, so every restore needs a confirmation.
- **A MySQL server is one node in the tree** (ADR-083). Sessions opened from it use the profile's database.

## Tests

The development machine has no client programs, so `scripts/test-mysql-tools` runs them from the `mysql:8.4` and `mariadb:11.8` images (`SAVESLOT_TEST_MYSQL_BIN`). SaveSlot then starts `docker`, not the program itself: the password checks on the process's arguments and environment, and cancelling a run, are proven against the wrapper only.
