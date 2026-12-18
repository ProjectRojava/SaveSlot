# MySQL and MariaDB

SaveSlot connects to **MySQL** (8.0, 8.4 and 9) and **MariaDB** (10.11 and 11.8). One connection form and one session type cover both: the server says which it is when you connect, and SaveSlot follows what the server reports, not the URL you typed (a `mysql://` address that points at a MariaDB server gets MariaDB behaviour).

This page says what works in this version. MySQL and MariaDB support arrives in steps; what is not here yet is listed at the end, so nothing below is promised that you cannot use.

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

Views are read-only. Generated columns are read-only; an auto-increment column takes the value you give it, or the next number when you leave it empty.

The structure view lists the foreign keys of a table and the foreign keys of **tables in the same database** that point at it. A foreign key from a table in another database to this one is not listed: finding it means opening every table on the server, which takes seconds per click on MariaDB once the server holds thousands of tables.

## What is not available yet

These parts of MySQL and MariaDB support arrive in later steps of version 0.9; until then the matching features do not work for these connections:

- the data grid, paging, sorting, filtering and applying edits (16e);
- the explorer's lists of relations with sizes, and the column lists that other tools use (16f, 16g);
- schema diff and DDL generation, import, export, dump and restore (16h–16j);
- roles, privileges and server administration (16k);
- the connection form's *Session* tab shows only the statement timeout and the keep-alive interval.

Running SQL in the editor, bound parameters, cancelling a statement, transactions and the object model work now.
