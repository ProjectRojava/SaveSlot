# ADR-083: MySQL and MariaDB dialects, server facts, capabilities and the object mapping

- **Status:** Accepted for Phase 16a (the pure core pieces are built; the driver follows ADR-082). Builds on ADR-017, ADR-022, ADR-003.

## Engines and flavour

- `EngineKind::MySql` and `EngineKind::MariaDb` stay two kinds. The URL scheme (`mysql://`, `mariadb://`) only picks the profile's engine; after connecting, **the server's version string decides** (`flavor_from_version`: it names MariaDB or not), so a `mysql://` URL to a MariaDB server gets MariaDB's capabilities.
- `ServerInfo.mysql: Option<MySqlServerInfo>` carries `flavor`, `sql_mode`, `lower_case_table_names` and `character_set_server`, read once at connect. The lexer and the dialect take them as configuration; nothing else queries them.
- URLs: `mysql://user:password@host:3306/database`, default port 3306, default user `root`, no default database. The TLS options keep the `sslmode`, `sslrootcert`, `sslcert` and `sslkey` names so one TLS model serves every engine.

## Dialects (`saveslot-core::mysql`)

- **Identifiers** use backticks, doubled when embedded; backticks are valid in every `sql_mode`, so `ANSI_QUOTES` changes nothing SaveSlot writes.
- **Literals** are single-quoted, `'` doubled. Backslash (and NUL, as `\0`) is escaped unless `NO_BACKSLASH_ESCAPES` is in the session's `sql_mode`. Because `Dialect` has no server context, `dialect_for_server(engine, sql_mode)` returns one of four statics (flavour × that mode); `dialect_for(engine)` is the default-mode one. Callers that hold a `ServerInfo` must use the former for literals; 16b and 16e move them over.
- **Parameters.** The planners keep emitting `$n` markers, as the SQLite dialect does. `typed_param` is the **bare marker**, not a `CAST`: the server converts a string to the column's type exactly (checked on MySQL 8.4 and MariaDB 11.8: `bigint_col = '9007199254740993'` matches that row and not its neighbour), `CAST` has no `INT` or `VARCHAR` target, and `CAST('abc' AS SIGNED)` would turn invalid input into 0 where an assignment fails under strict mode. **`FLOAT` is the one exception**: the server compares it as a double, so a bare string never matches; `typed_param` returns `CAST($n AS FLOAT)` for a type starting with `float` (S23, all five servers). `BIT` needs no cast: the driver shows it as an unsigned decimal and `bit_col = '5'` matches. `text_param` and `text_expr` are `CAST(… AS CHAR)`.
- **A text value is read as the number it starts with.** Bound to an integer column, `'1; DROP TABLE t; --'` compares as `1` (a warning, no error) where PostgreSQL refuses the statement. The value is still only data, nothing runs, but a typo such as `'12abc'` matches row 12 instead of failing. The conformance test for bound values expects exactly that on MySQL and MariaDB.
- **The wire protocol has only positional `?`.** `positionalize(sql, params, no_backslash_escapes)` rewrites `$n` to `?` in order of appearance and repeats the value of a reused marker, so a plan that uses `$1` twice or out of order binds correctly; markers inside strings, identifiers and comments are left alone. It carries its own small scanner until 16f gives the lexer a MySQL configuration.
- **A `FLOAT` is read as `CAST(col AS DOUBLE)`**: the wire text has 6 significant digits and does not cast back to the stored value (16777216 prints as `16777200`), which would make every float edit a false conflict. The projection is built in 16g.
- **Text comparison is not exact by default.** `CAST(x AS CHAR)` compares `'ABC'` equal to `'abc'` and `'a'` equal to `'a '`; `CAST(x AS BINARY)` compares exactly (verified on both servers). The optimistic check in 16e must compare through `BINARY`, or a concurrent change in case or trailing spaces goes unseen.
- Read-only sessions run `SET SESSION TRANSACTION READ ONLY`. NULLs sort first ascending. `EXPLAIN` forms: `EXPLAIN stmt`; analyze is `EXPLAIN ANALYZE stmt` (MySQL 8.0.18+) or `ANALYZE stmt` (MariaDB). The default schema is the session's current database, which a static string cannot name, so `default_schema()` is empty and resolution takes it from the session (16g).

## Connections (16c)

- **`prefer` encrypts when it can.** TLS is tried without verification and the connection falls back to plain only when the server says it has no TLS. The connection summary reports what the server negotiated (`Ssl_cipher`), never what was asked for.
- **`verify-ca` is refused.** `mysql_async` 0.37.1 skips a host-name mismatch only when the TLS error text contains `NotValidForName`, which current rustls no longer prints, so the chain cannot be checked without the name. The mode returns an error naming `verify-full` instead of checking more or less than asked. Revisit when the driver is fixed.
- **`caching_sha2_password` over a plain link needs the user's say-so.** Its full authentication encrypts the password with an RSA key the server sends over the same link, which anyone on the path can replace. The server's greeting names its default plugin; with TLS off and a password set, a connection whose greeting names `caching_sha2_password` is refused unless the profile option `mysql.allow_rsa_password_exchange` is `true`. This is conservative: an account that uses another plugin on such a server is refused too. Sockets are local and exempt.
- **Proxies** dial the tunnel first (so a refusal is the proxy's error), then hand it to the driver through a one-shot forwarder on `127.0.0.1`; certificates are checked against the profile's host. A local process that connects to that port before the driver does gets the tunnel, not the credentials.
- **Socket files**: a host that starts with `/` (or `\\` for a Windows pipe) is a socket path. The pipe form is untested.

## Error positions

A MySQL syntax error carries no offset, only `near '<rest of the statement>' at line N`. MySQL cuts the quoted rest at 80 characters and MariaDB at 77 plus `...`; MariaDB's line number can be wrong after a multi-line string (it says line 1 for a token on line 2). `saveslot_core::error_position(message, statement)` therefore treats the fragment as the evidence: an uncut fragment is the statement's tail and matches there exactly, a cut one is searched from the reported line, and an empty one means the end of the statement. It returns a byte offset on a character boundary; `MySqlError::into_core_for(statement)` turns it into `DbError.position` (1-based characters). `statement` must be the text actually sent, so a caller that wraps a statement (the bounded `SELECT * FROM (…) LIMIT n+1` form) subtracts its prefix, as it does for PostgreSQL.

## Capabilities

`EngineKind::capabilities()` gives the set an engine kind can ever reach; the connected `ServerInfo` narrows it by version. New flags: `IMPLICIT_COMMIT_DDL` (DDL commits the open transaction; the inverse of `TRANSACTIONAL_DDL`), `AUTO_INCREMENT`, `MYSQL_CLIENT_TOOLS`. MariaDB adds `RETURNING`; MySQL does not have it. **A flag is added by the subphase that builds its feature** (events in 16d, `LOAD DATA LOCAL` in 16b and 16i, roles, activity and locks in 16k), so the UI never offers a view that does not exist. MySQL and MariaDB have `SCHEMAS` but not `MULTIPLE_DATABASES`.

## Object mapping

A MySQL server is one database node; its "databases" are schemas under it (as DataGrip shows them). `mysql`, `information_schema`, `performance_schema` and `sys` are system schemas, grouped and hidden by the usual visibility rules (16d).

### Model decisions (16d)

- **Ids.** Tables and views are `[schema, name]`; routines, triggers and events are `[schema, kind, name]`, because MySQL lets a function and a procedure, or a trigger and a table, share a name; accounts are `[kind, user, host]` (`'a'@'x'` and `'a'@'y'` are different accounts). The server node is named `server`.
- **`source` is the whole `SHOW CREATE` statement**, `DEFINER` and `sql_mode` included, read at the sources level or on demand. Nothing rewrites it; DDL generation (16h) treats a MySQL source as a full statement, not a body.
- **Optional catalog parts are probed, not versioned.** `CatalogShape` records whether `check_constraints`, index expressions and the `enforced` column exist; code never compares version numbers for them.
- **Statistics are fresh or absent.** MySQL caches `information_schema` statistics for 24 hours, so a model read sets `information_schema_stats_expiry = 0` for the session; a counter the server reports as NULL stays unknown rather than 1.
- **Defaults are SQL text.** MariaDB reports them as SQL (`'new'`, the word `NULL` for none); MySQL reports bare values, which are quoted by column type. MariaDB's `JSON` is `LONGTEXT` plus a `json_valid` check: the column is typed `json` and the check is not listed.
- **The fingerprint is a server-side hash of definitions** (tables, columns, indexes, keys, checks, views, routines and their parameters, triggers, events), not `update_time`: InnoDB moves it with every `INSERT` and leaves it NULL after a column change. Row counts, the auto-increment counter and cardinality are left out on purpose.
- **`TableDescription`** is the model's table narrowed to one name by the same catalog queries, then converted. An `AUTO_INCREMENT` column is `IdentityByDefault` (editable), generated columns `Stored`/`Virtual` (read-only), an invisible column `hidden`. Row identity is the primary key, else the narrowest all-`NOT NULL` unique key, else read-only (ADR-009).
- **Accounts are listed only with the rights to read them**; without, the model loads and the driver says why (shown in 16j).
- **Not read in 16d:** dependency edges between views and tables, partitions, per-relation sizes (16f).

## Not decided here

The lexer and grammar flags (16f), the DDL and diff rules (16h), and the introspection queries (16d) have their own subphases and add to this ADR's list of facts if they change it.
