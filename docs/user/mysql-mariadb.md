# MySQL and MariaDB

SaveSlot connects to **MySQL** (8.0, 8.4 and 9) and **MariaDB** (10.11, 11.8 and 12.3). One connection form and one session type cover both: the server says which it is when you connect, and SaveSlot follows what the server reports, not the URL you typed (a `mysql://` address that points at a MariaDB server gets MariaDB behaviour).

MySQL and MariaDB are **Tier 2** engines: everything listed below works and is tested on every supported version, and the places where they differ from PostgreSQL, or where something is missing, are listed under [Known differences and gaps](#known-differences-and-gaps).

## What works

| Area | What you get | More |
|---|---|---|
| Connecting | TLS, socket files, SOCKS5 and HTTP proxies, `~/.my.cnf`, read-only profiles | [Connections](connections.md#mysql-and-mariadb) |
| Explorer | Tables, views, routines, triggers, events, accounts; source of every object | below |
| Queries | Editor with completion and inspections, bound parameters, cancel, scripts with `DELIMITER` | below |
| Data | Grid with paging, sorting and filtering; editing with conflict checks; Manual and Smart transactions | [Editing data](editing-data.md), [Transactions](transactions.md) |
| Structure | Table and object dialogs, schema compare, SQL files as a source | [Schema tools](schema-tools.md) |
| Moving data | Import, export, copy between servers, generated test data, dump and restore | [Importing](importing.md), [Exporting](exporting.md), [Copying](copying.md), [Dump and restore](dump-restore.md) |
| Explain | Explain and Explain Analyze with tree, diagram, flame graph and advice | [Query performance](query-performance.md) |
| Administration | Activity, locks, server settings, top statements, users, roles and grants, table maintenance | [Administration](administration.md#mysql-and-mariadb) |

The versions tested are MySQL 8.0, 8.4 and 9, and MariaDB 10.11, 11.8 and 12.3. Older servers may connect, but are not tested; features they lack are refused with the reason.

## Connecting

1. **New connection** → *Database type* → **MySQL**. The port becomes 3306. A `mysql://` or `mariadb://` URL pasted into the box fills the form.
2. Choose where the password comes from: the OS keychain, a prompt, or `~/.my.cnf`. Passwords are never kept in the config file or in the URL.
3. **Test connection** reports the server (MySQL or MariaDB) and its version, whether the link is encrypted and whether the certificate was verified, and how long the connection took.

TLS, sockets, proxies, `~/.my.cnf` and the rules for sending a password over an unencrypted link are described under [Connections](connections.md#mysql-and-mariadb).

Read-only profiles are enforced by the server: SaveSlot asks the session to be read-only and **refuses to connect** if the server does not accept that, instead of connecting writable.

## How a server maps to the explorer

A MySQL server has no "database inside a database". SaveSlot shows the **server** as the one database and each MySQL database (what `SHOW DATABASES` lists) as a **schema** under it. Tables, views and routines are therefore found as `schema.name`, as in the other engines.

- The system databases `mysql`, `information_schema`, `performance_schema` and `sys` are grouped as system schemas and hidden unless you show them.
- Only databases your account may see are listed.

### Which objects appear

| Group | What it holds |
|---|---|
| Tables | Tables, with their engine, row format, character set, collation and next auto-increment value |
| Views | Views, with their check option and definer |
| Functions, Procedures | Stored routines, with their parameters |
| Triggers | Triggers, under the table they belong to |
| Events | Scheduled events: schedule, status, definer |
| Users, Roles | Accounts (see below) |

Columns show their type as the server writes it (`int unsigned`, `varchar(40)`), their default, comment and character set, and whether they are **generated** (stored or virtual), **auto-increment**, **invisible** (MySQL 8) or **unsigned**. `ENUM` and `SET` columns keep their labels in declared order. Indexes include `FULLTEXT`, `SPATIAL`, functional and prefix-length keys (`note(20)`). Foreign keys show their `ON UPDATE` and `ON DELETE` actions, and checks show their expression.

A MariaDB `JSON` column is stored as text with a validity check; SaveSlot shows it as `json` and does not list that check as a constraint of yours.

### Source of every object

Open **View source** on a view, function, procedure, trigger or event to see the full `CREATE` statement exactly as the server prints it (`SHOW CREATE …`), including `DEFINER` and the settings in effect when it was created. SaveSlot does not rewrite it. A routine, trigger or event you may not read (no `SHOW_ROUTINE`, `TRIGGER` or `EVENT` privilege) shows no source instead of an error.

### Accounts

Users and roles are listed under the server when your account may read the `mysql` database. If it may not, SaveSlot says so in the log and leaves the groups out; the rest of the explorer is not affected. A MySQL account counts as a role when it is granted to someone, or is locked with an expired password; MariaDB says which accounts are roles.

## Staying up to date

SaveSlot keeps the structure it read, so the explorer opens at once and works offline. When you reconnect, it asks the server for one **fingerprint per database**: a hash of the definitions of every table, column, index, key, check, view, routine, trigger and event. If the fingerprint is the same, nothing is read again. If it differs, only that database is read again.

- Inserting, updating and deleting rows does not change the fingerprint, and neither does the auto-increment counter moving on.
- Any change to a definition does: adding a column, dropping an index, renaming a table, replacing a view, changing a comment.
- A change made by someone else is therefore noticed the next time SaveSlot checks, even when MySQL itself does not record a time for it (InnoDB keeps no update time for a table's structure).

## Editing rows

A table's rows can be edited when SaveSlot can tell which row is which, in this order:

1. the **primary key**;
2. else the **narrowest unique key** whose columns are all `NOT NULL`;
3. else the table is **read-only**, and the structure view says why.

Views are read-only. Generated columns are read-only; an auto-increment column takes the value you give it, or the next number when you leave it empty, and the grid shows the number the server chose as soon as the row is inserted.

### How changes are checked and applied

- **Every edited value is checked byte for byte.** Before changing a row, SaveSlot checks that the columns you edited, and the row's key, still hold what you saw. MySQL and MariaDB compare text through the column's collation, which treats `abc` and `ABC` (and `a` and `a ` with a trailing space) as equal, so a plain comparison would miss someone else's change of only a letter's case or a trailing space. SaveSlot compares the bytes instead, and reports such a change as a conflict.
- **A row you did not change still counts.** When you save a value that is the same as the stored one, the row still counts as found, not as a conflict.
- **No `RETURNING` on MySQL.** MySQL cannot hand back a row it has just written, so SaveSlot reads the new row again by its key (for an auto-increment key, by the number the server generated) and shows what the server stored. MariaDB writes inserts with `RETURNING`.
- **Deadlocks are retried.** If the server stops one of your changes because another transaction was waiting on it (a deadlock, or a lock wait that timed out), SaveSlot tries again, a few times with a pause between tries. It never retries a commit whose outcome is unknown: if the connection is lost while committing, it reloads the table, keeps your changes and tells you.
- **Applying never commits your own transaction.** If the console of the connection has a transaction open, applying is refused until you commit or roll it back, because starting the apply would commit it.

### Value editors

`ENUM` columns offer their labels in a list; `SET` columns offer one button per label and write the chosen ones in declared order (`a,c`), or an empty value when none is chosen. `BIT(n)` columns open a text editor that accepts a whole number or a bit string such as `b'101'`, and refuses a value that does not fit in `n` bits. `BLOB` and `BINARY` columns open the binary editor. Spatial columns show their value as hex and are read-only in effect: the server refuses a value that is not valid geometry, and nothing is written.

## Statements that commit on their own

In MySQL and MariaDB, most DDL (`CREATE`, `ALTER`, `DROP`, `RENAME`, `TRUNCATE`), `BEGIN` and `START TRANSACTION`, `SET autocommit = 1`, `LOCK TABLES` and `UNLOCK TABLES`, `ANALYZE`/`OPTIMIZE`/`REPAIR`/`CHECK TABLE`, `FLUSH` and the account statements (`CREATE USER`, `GRANT`, `REVOKE`, `SET PASSWORD` …) commit the open transaction **before and after they run**. They cannot be rolled back and they cannot be part of a transaction.

In **Manual** and **Smart** mode, when work is waiting in an open transaction and you run such a statement, SaveSlot asks first: *Statement N commits the open transaction.* **Run** goes ahead, **Cancel** keeps the transaction open. It also asks when an earlier statement of the same script has changed data and a later one commits it. It does not ask in Auto-commit, where nothing is waiting, when the transaction holds no changes yet, or for `CREATE TEMPORARY TABLE` and `DROP TEMPORARY TABLE`, which do not commit. A **dry run** of a script that contains such a statement is refused, because the server would keep the statement and the rollback would undo nothing.

The structure view lists the foreign keys of a table and the foreign keys of **tables in the same database** that point at it. A foreign key from a table in another database to this one is not listed: finding it means opening every table on the server, which takes seconds per click on MariaDB once the server holds thousands of tables.

## Scripts, `DELIMITER` and routines

SaveSlot ends a statement where the server would: a `;` inside a string, a backtick name, a `#` or `-- ` comment, or a `/* … */` comment does not end it. What a quote means depends on the connection's `sql_mode`: with `ANSI_QUOTES`, `"x"` is a name, not a string, and with `NO_BACKSLASH_ESCAPES`, `\` is an ordinary character. SaveSlot reads the mode the server reports when it connects.

A routine, trigger or event whose body is a `BEGIN … END` block runs as one statement, even though the body has `;` of its own. Blocks inside it (`IF … END IF`, `CASE … END CASE`, `WHILE`, `LOOP`, `REPEAT`) can nest. A script copied from the `mysql` client works too: a line `DELIMITER $$` changes the terminator to `$$`, and `DELIMITER ;` puts it back. These lines are commands for the client; SaveSlot does not send them to the server.

Comments of the form `/*!50100 … */` (and MariaDB's `/*M!100100 … */`) are run by a server at or above that version, so SaveSlot reads what is inside them as code, and a `;` inside ends a statement. For a newer version they are comments. SaveSlot takes the version from the connected server.

If a `BEGIN` has no matching `END`, the statement runs to the end of the text and SaveSlot reports the missing `END`.

## Writing queries

The editor reads names the way the server does. Table and database names follow the server's `lower_case_table_names` (exact on a case-sensitive server, any case otherwise); columns and aliases never care about case. `USE database` changes where the statements after it look for unqualified names, and `@variable` and `@@system_variable` are never reported as unknown names.

| Name | Compared |
|---|---|
| Tables and databases, `lower_case_table_names = 0` (the Linux default) | exactly, quoted or not |
| Tables and databases, `lower_case_table_names = 1` or `2` | without regard to case |
| Columns, aliases, routines, triggers | without regard to case, always |

While the server's setting is not known, table names are matched without regard to case, so nothing is reported wrongly.

Completion knows MySQL and MariaDB forms: table options (`ENGINE`, `AUTO_INCREMENT`, `DEFAULT CHARSET`, …) after the column list of `CREATE TABLE`; `USE INDEX`, `IGNORE INDEX` and `FORCE INDEX` after a table in `FROM` or `JOIN`, and the table's index names inside their parentheses; the target table's columns after `ON DUPLICATE KEY UPDATE`; and the shape of a JSON path after `->` and `->>`. Names that need quoting are inserted in backticks.

Three inspections are specific to these servers (see [Inspections](inspections.md)): a statement that commits the open transaction by itself (`implicit-commit-in-transaction`), a column that is neither grouped nor aggregated when the session's `sql_mode` lacks `ONLY_FULL_GROUP_BY` (`non-aggregated-column`), and syntax the connected server's version does not have (`unsupported-syntax-for-version`). They stay quiet while the setting or version they need is unknown.

## Changing structure

**New table…** and **Modify table…** work on these servers. The Options tab has the engine, character set, collation and row format, and for a new table the first `AUTO_INCREMENT` value; a column can be *unsigned* and have an *on update* expression. Options the server does not support are not shown (older servers lack some). Changes to one table go out as **one** `ALTER TABLE`, with foreign keys as separate statements. The *Algorithm* (`INSTANT`, `INPLACE`, `COPY`) and *Lock* (`NONE`, `SHARED`, `EXCLUSIVE`) choices are added to it, and the server refuses the change when it cannot do it that way.

- **No undo.** MySQL and MariaDB commit each DDL statement by themselves. The preview says so, the statements run one by one, and when one fails the earlier ones stay applied: the message names the failed statement and how many were applied. If the connection is lost in the middle, SaveSlot cannot know how far it got, reads the schema again and tells you.
- **Renaming a column** uses `RENAME COLUMN` (MySQL 8.0, MariaDB 10.5.2) and `CHANGE COLUMN`, which restates the definition, on older servers. A check constraint that reads the column is dropped first and added again with the new name.
- **Renaming a table or a column that a view or trigger reads is refused**, because the server would leave them reading a name that no longer exists. Change or drop them first.
- **Moving a column** is not offered for existing columns; a new column can be placed first or after another. A generated column whose expression changes is dropped and added again, so its values are computed anew.
- **Not available on these servers:** partial indexes (`WHERE`), `INCLUDE` columns and `NULLS NOT DISTINCT`. The dialog refuses them instead of writing something different. An invisible index cannot be written either.
- **Views, routines, triggers and events** are written from the text the server gave. A changed view is replaced (`CREATE OR REPLACE VIEW`); a changed routine, trigger or event is dropped and created again, so its privileges and any running event schedule start over. Routines and triggers are written with `DELIMITER`.

Comparing two schemas of these servers treats `int(11)` and `int`, `INTEGER`, `bool` and `tinyint(1)`, and names the server makes up (`PRIMARY`, `t_ibfk_1`, `t_chk_1`) as the same thing. Not compared: the next `AUTO_INCREMENT` value. MariaDB sequences are listed but their options are not read yet.

A foreign key needs an index on its columns. When a script drops the only one it can use, the same `ALTER TABLE` adds an index with the name of the foreign key, because the server would refuse the change otherwise.

## Known differences and gaps

**Explorer**

- The sizes in **Info and sizes** are the server's estimates (table and indexes). After a large change they can lag until **Maintenance… → Analyze** runs. A view has none.
- **Dependencies** does not list which views read a table.
- Partitions are not read, and the options of MariaDB sequences are not shown.
- A foreign key from a table in another database is not listed on the table it points at.

**Running SQL**

- The server's warnings (`SHOW WARNINGS`) are not shown; run it in the console after a statement to see them.
- There is no transactional DDL: a schema change that fails part-way keeps the statements that already ran.

**Connecting**

- TLS `verify-ca` is refused: the driver cannot check the certificate chain without the host name. Use `verify-full`.
- A socket path is not read from `my.cnf`; type it into *Socket file*. Windows named pipes are untested.
- The *Session* tab has the statement timeout and the keep-alive interval only.

**Moving data**

- Dump and restore need the servers' own client programs, and do not read your `~/.my.cnf`.
- Every restore asks for confirmation, because a dump drops the tables it recreates.
- A table that is not transactional (MyISAM) is loaded row by row, and a load stopped part-way keeps the rows already inserted.
- Upsert export for MySQL needs 8.0.19 or newer.
- Copying a **query result** (not a table) with a time zone from PostgreSQL to MariaDB fails those rows with an error. Copy the table, or convert the value in the query.
- A foreign key copied into MySQL or MariaDB gets the name the server chooses.

**Explain**

- MySQL gives no measurements for a plain single-table `INSERT`, `UPDATE` or `DELETE`; see [Query performance](query-performance.md#mysql-and-mariadb).
- A write is measured only when every table it touches can be rolled back.

**Administration**

- **Locks** shows InnoDB row and table lock waits. A statement waiting for a metadata lock (DDL behind an open transaction) appears in **Activity**, not in Locks.
- Only the sessions of the running SaveSlot are marked as its own; a second SaveSlot shows up as any other client.
- The grants editor edits table and database privileges, not column, routine or server-wide ones. Run `SHOW GRANTS FOR 'user'@'host'` to see everything an account holds.
- A statement digest in **Top statements** cannot be explained, because the values are replaced by `?`.
- Maintenance works on one table at a time.
- On a server with `NO_BACKSLASH_ESCAPES`, an account or role name that contains a backslash is written wrongly by the dialogs; use the console for such a name.
