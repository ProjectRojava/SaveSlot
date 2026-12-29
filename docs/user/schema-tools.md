# Schema tools

## Dropping an object

Right-click a table, view or other object in the explorer and choose **Drop…**.

SaveSlot first reads the current state of the database, then shows:

- **What depends on the object**, directly and indirectly: what would be dropped with it, what would lose
  columns, which tables would be changed, and what may stop working.
- **The exact SQL** that will run.

On PostgreSQL and CockroachDB you can tick **CASCADE** to drop the dependents too. Without it the server refuses
the drop while something depends on the object, and nothing changes. SQLite has no `CASCADE`: SaveSlot lists the
views that would break and the triggers that go with a table.

On a large CockroachDB database the list can take a few seconds per schema to load.

## Before anything runs

- A **read-only** connection cannot drop anything.
- A connection tagged **production**, or one whose guard rails ask for confirmation, needs a tick in a
  confirmation box. Guard rails set to block drops stop it.
- If you have unsaved changes in the data editor, apply or discard them first.

## When it runs, and when it fails

The statement you saw is the statement that runs, and it is recorded in history. **Stop** cancels it. Once the
drop succeeds, tabs showing anything it removed close.

- On PostgreSQL and SQLite the change runs in a transaction: if it fails, nothing changes.
- CockroachDB cannot undo a schema change in a transaction in all cases, so SaveSlot does not rely on one there.
- MySQL and MariaDB commit each DDL statement by themselves. The change runs one statement at a time, the preview
  says so, and when one fails the earlier ones stay applied: the message names the failed statement and how many
  were applied. See [MySQL and MariaDB](mysql-mariadb.md#changing-structure).
- If the connection is lost at the last moment, or CockroachDB reports that a change failed after committing,
  SaveSlot cannot know what happened. It does not retry. It reads the schema again and tells you; check what is
  there before running anything else.

## New and modified tables

Right-click a schema and choose **New table…**, or right-click a table and choose **Modify table…** (also on the
table's Structure tab).

**New table…** opens the form in a dialog. **Modify table…** opens the table's tab and puts the form in place of its
Structure view, with the whole tab to work in; the DDL view still shows the table as it is. Choosing **Modify
table…** again goes back to the form you left, edits included. **Cancel** asks before discarding edits, and so do
closing the tab, disconnecting and quitting. After **Execute** the Structure view comes back, showing the new
definition; if you renamed the table, it opens under its new name.

The form has a section each for columns, keys, foreign keys, checks, indexes and the table comment. Each column is one row: name, type, **Not null**, the key toggle for the primary key, and default. The sliders button on a row opens its other settings: generated expression, collation, identity and comment; it is highlighted when one of them is set. Columns you added are marked **new**. Below it are
the statements that would run, updated as you type. Anything that would delete data is marked **Careful**.

- **Renaming** a column or the table keeps its data. Renames run before the other changes.
- **Reordering** columns is offered for new tables on every engine, and for existing tables on SQLite, where
  SaveSlot rebuilds the table to do it.
- On **SQLite**, changes that `ALTER TABLE` cannot make are done by rebuilding the table: a new table is created,
  the rows are copied, and the old one is replaced. Views and triggers that use it are created again. A rename
  cannot be combined with a rebuild when views or triggers use the table: rename first, then make the other change.
- On **CockroachDB**, a table used by a view or trigger cannot be renamed, and the type of a primary key column cannot
  be changed. Before CockroachDB 26.4 the type of a column in any index cannot be changed either: drop the index,
  change the type, then create the index again. The form says so and runs nothing. Schema compare says the same in
  place of the script.
- Where a view has to be dropped and created again, its owner, privileges and triggers are put back.

The form reads only the table and what a change to it can touch: views over it, its sequences and partitions, and
the tables whose foreign keys point at it. A name already taken in the schema is therefore not flagged while you
type; the server refuses the rename and nothing runs.

**Execute** reads the table again first. If it changed on the server while the form was open, nothing runs; your
edits are moved onto the new version and the form lists what changed. Check the statements and run again.

**Copy SQL** copies the statements, and **Open in console** puts them in a new query tab. Read-only connections
cannot execute. Production connections need the confirmation box. Modify table is not opened while you have pending
data edits, and **Execute** refuses if you made some in the meantime: apply or discard them first.

The form does not edit triggers, rules, policies or grants; see [functions and triggers](routines.md).

### Partitioning (PostgreSQL)

A new table can be partitioned by **range**, **list** or **hash** of a column or expression. **Add partition**
takes a name and a bound, such as `FOR VALUES FROM (1) TO (100)`, `FOR VALUES IN ('a', 'b')` or `DEFAULT`. A
table that exists cannot be partitioned or repartitioned, but partitions can be added to one that is partitioned.
To remove a partition, drop it from the explorer.

### Options

PostgreSQL: storage parameters as `name=value` (for example `fillfactor=70`), tablespace and unlogged.
PostgreSQL and CockroachDB: row-level security, and whether it applies to the owner too.

## Other objects

These dialogs work like the table form: the statements below the fields are the ones that run, **Copy SQL** and
**Open in console** do not run anything, read-only connections cannot execute, and production connections need
the confirmation box. **Execute** first checks that the object is as it was when the dialog opened; if not, nothing
runs. An existing object cannot be renamed here.

| Object | Create from | Change from | Engines |
| --- | --- | --- | --- |
| View | schema: **New view…** | the view: **Modify…** | all |
| Materialized view | schema | the view: **Modify…** | PostgreSQL |
| Index | table: **New index…** | the index: **Modify index…** | all |
| Sequence | schema | the sequence: **Modify…** | PostgreSQL, CockroachDB |
| Schema | database: **New schema…** | schema: **Modify schema…** | PostgreSQL, CockroachDB |
| Enum and composite types | schema | the type: **Modify…** | PostgreSQL, CockroachDB |
| Domain | schema: **New domain…** | the domain: **Modify…** | PostgreSQL |
| Extension | database: **New extension…** | the extension: **Modify…** | PostgreSQL |
| Role | database: **Roles…** | database: **Roles…** | PostgreSQL, CockroachDB |
| Function, procedure, trigger, rule | see [functions and triggers](routines.md) | | |

### Views

Write one query, starting with `SELECT` or `WITH`. **Show columns** asks the server which columns it returns
without reading any row. A changed view is usually dropped and created again, with its owner, privileges and
triggers put back; a materialized view loses its stored rows and is filled again. The server refuses the change
if something else depends on the view.

### Indexes

List columns or expressions, such as `name, lower(email) desc`. Leave the name empty to have one chosen. A changed
index is dropped and built again. On PostgreSQL, **Build without locking (CONCURRENTLY)** lets writes go on while
the index is built. It runs on its own, outside a transaction, and if it fails the server can leave an invalid
index behind that you have to drop.

### Sequences, types and domains

A sequence takes its type, start, step, limits, cache and whether it starts again at the end. Enum values go one
on each line. Removing or reordering values replaces the type and converts the columns that use it, which the
server refuses if a row holds a removed value. Composite attributes are written `name type`, domain checks
`name CHECK (VALUE …)`.

### Schemas, extensions and roles

A schema has a name and an owner. An extension is chosen from those the server can install, with a version;
choosing a newer version updates it. A role has a name and the attributes can log in, superuser, create databases
and create roles. SaveSlot does not set passwords here, so none appears in a preview or in history.

## Generating SQL

Right-click a schema, a table, a view or another object in the explorer and choose **Generate SQL…**. A tool
window opens with the script. On the left, tick the objects to include; what belongs to a table (indexes,
constraints, triggers, its sequences and partitions) comes with it. Extensions come only with a whole schema.

| Option | What it adds |
|---|---|
| Drop first | `DROP … IF EXISTS` for everything chosen, ahead of the rest. On a server it uses `CASCADE`, which also drops objects **outside** your selection that depend on these. Read the script before running it. |
| IF NOT EXISTS | Skips objects that are already there, where the server allows it |
| Owners, Grants | Who owns each object and who may use it (PostgreSQL, CockroachDB) |
| Comments | `COMMENT ON` statements (on by default) |
| Data | The tables' rows, as `INSERT` statements or as `COPY` data (PostgreSQL, CockroachDB) |

**Copy SQL** and **Open in console** give the script without rows. **Save to file…** writes it with them, on a
connection of its own, and shows the progress under background tasks, where you can cancel it. A cancelled or
failed save leaves no file. Nothing is run from this window.

With data, the script creates the tables, loads the rows, and only then adds foreign keys, views and triggers,
so that nothing gets in the way of the rows. It also moves sequences past the loaded values.

Things to know:

- On PostgreSQL and CockroachDB each table is read at the moment its turn comes. If others are writing while you
  save, rows of different tables may not agree, and a foreign key at the end of the script can then fail. Save
  from a quiet database when that matters. SQLite reads everything in one transaction.
- A `COPY` script runs with `psql` only: the console and **Run SQL file…** refuse it.
- A SQLite script turns foreign key checks off while it runs and on again at the end. SQLite ignores that switch
  inside a transaction, so run the file without "single transaction".
- A selection does not pull in what it needs: a table that uses a type or refers to a table you left out fails to
  load into an empty database.

## DDL folders

A [DDL folder](connections.md#ddl-folders) opens in the normal window. The explorer shows one database, named after the data source, with the schemas and objects the files define. Search, **Find usages**, bookmarks, dependencies, diagrams, **Generate SQL**, **Copy DDL**, **Save model snapshot** and schema compare work. Whatever needs a server is not shown, such as running a query, opening a table's data, importing and changing tables. The status bar shows "DDL folder" and the dialect.

Query tabs and files complete names and check your SQL against the folder. There is no **Run**.

Press Enter or double-click on an object to open its file, with the cursor on the statement that created it. A column, index or constraint without a statement of its own opens its table's. An object that is changed later with `ALTER TABLE` still opens at its `CREATE`.

SaveSlot follows the files. A saved change to a `.sql` file shows up within about a second, or later for a folder that is slow to read; text you have not saved does not count. Where the system cannot watch the folder, as on some network drives, SaveSlot looks every 3 seconds and tells you so. **Refresh** reads the folder again. If the folder goes away, the last structure stays and you are told.

### What is not read

Click **not read** in the status bar, or choose **Show problems** in **Find action**, to open the **Problems** tab. Above the list is the number of problems. Each row has the reason, the start of the statement below it, and the file and line on the right. Click a row to open it. A row without a place in a file does not open, such as a reference to a table that no file defines.

- **Not read** means the structure shown lacks something a file says. These are counted. Examples: a kind of statement SaveSlot does not know, a file that is not UTF-8, a link, or a reference to a table that no file defines. [Comparing schemas](#comparing-schemas) lists more.
- **Skipped** covers data, settings and transaction statements. Turn on **Show skipped** to see them.

Do not trust a result until you have looked at what was not read.

A CockroachDB `CREATE TABLE` with `INDEX` or `UNIQUE INDEX` inside it, as `SHOW CREATE TABLE` prints it, is not read: the table is listed in **Problems** and is missing. Write each index as a `CREATE INDEX` statement of its own.

### Limits

- If you have added lines above a statement and not saved them, the cursor lands that many lines too high.
- On CockroachDB, `int` in the arguments of a function can show as a difference in compare.
- On CockroachDB, so can columns made with `serial` or `int`, if you changed the server settings for serial numbers or for the size of `int`.
- More than 32 MB of `.sql` files is refused. Links inside the folder are not followed, and the `.git` folder is left out.
- SaveSlot never writes to the folder for you. You can edit the files yourself and save them.

## Comparing schemas

Right-click a schema and choose **Compare schema…**. Each side is one of:

- **Database**: a schema of this connection.
- **Snapshot**: a schema as it was when you chose **Save model snapshot** on it. To compare two connections,
  save a snapshot in one and pick it in the other.
- **DDL files**: a folder of `.sql` files, read in name order, subfolders included. The `.git` folder is left out.
  More than 32 MB of files is refused. Links are not followed. A file or link that is not read is listed above the
  result, and the others are compared.
- **DDL source**: a [DDL folder](connections.md#ddl-folders) you have saved, on this computer or in the open
  workspace. It is read with its own dialect, schema and **Read first** order. Its dialect must fit the other side:
  PostgreSQL and CockroachDB fit each other; SQLite, MySQL and MariaDB only themselves.

One schema is compared. If both sides are folders, it is the default schema of the first saved folder. In a DDL
folder's own window, **Database** means that folder's schemas. To compare a folder with a live database, connect to
the database and choose **DDL source**. If the script changes the folder, you can copy or save it; SaveSlot does not
write it into your files.

On MySQL and MariaDB the database is the schema, so a DDL source written for the schema `shop` defines nothing in the
database `shop_dev`. Choose **DDL files** and the same folder instead: names written without a schema are then read as
`shop_dev`. The files are read in name order, so the source's **Read first** does not apply.

Schemas are compared by name. **The script makes** says which side the script changes: *left like right* or *right
like left*. Press **Compare**. The list shows what the script drops, creates and changes, by kind of object; an object
that is dropped and made again is one line. Click a line to see the object's definition on both sides, above the
script. **Show equal objects** lists the rest.
**Owners** and **Grants** take effect the next time you press **Compare**.

Files are not run. SaveSlot reads the `CREATE`, `ALTER`, `DROP`, `COMMENT` and `GRANT` statements in them.
What it cannot read is listed above the result with its file and line; check those before trusting the
differences. A definition written differently by hand from how the database spells it can show as a difference.

On MySQL and MariaDB the files are read with their spelling: backticks, `KEY` and `UNIQUE KEY`, `AUTO_INCREMENT`,
table options after the closing parenthesis, `USE db`, and procedures, functions, triggers and events wrapped in
`DELIMITER`. Partitioned tables, `CREATE TABLE … LIKE` and `… AS SELECT`, and a `REFERENCES` clause inside a column
(which the server ignores) are listed as not read. A view you wrote by hand always differs from the live one, because
the server stores its own rewrite of the query.

### The migration script

Tick the changes to make. Ticking one also ticks what it needs. Changes that lose data start unticked and say
why. The script makes the ticked changes and no others: where SQLite needs the whole table to be built again,
columns, indexes, triggers and views you did not tick stay as they are. A view, trigger, index or constraint
that changed is dropped and made again, and the two changes are always ticked together; this is also so for a
constraint or unique index that only has another name on the other side. If two other changes can only be made
together, SaveSlot says what else to tick. If a script would also delete something you did not tick, such as a
partition with its rows, SaveSlot writes no script and names what would be lost and what to tick or untick.

A PostgreSQL table that becomes partitioned, or stops being so, is dropped with all its rows and made again. This
starts unticked. If you tick it, its foreign keys, triggers, policies and views are made again too, but not the
privileges you gave on it.

PostgreSQL deletes the triggers a partition has from its parent when the partition is detached. They are listed and
ticked with the detach, and made again if the other side has them. If the other side does not have one, both start
unticked.

A comparison is of one schema, but a PostgreSQL table can have partitions in other schemas. They are deleted with
their partitioned table, and lose a column with it. The warning on that change names each of them.

When other tables inherit from a table (`INHERITS`) and you drop one of its columns, those tables keep the column and
its values. The warning names the ones in other schemas; one in the schema you compare has a change of its own if it
should lose the column too. The table dialog does the same. Two things still reach the tables that inherit: a changed
column type, whose warning names them if data can be lost, and a dropped check constraint, which goes from them without
a warning.

If the side you change is a folder of files or a snapshot saved with SaveSlot 0.9, SaveSlot does not know about tables
in other schemas. The warning then says that they were not checked.

**Left becomes right** and **Right becomes left** choose which side the script changes.

The script is never run for you: **Copy SQL**, **Open in console** (when the changed side is a database) or
**Save to file…**. Read it first, and run it against the database you meant. A rename is only suggested: the
script drops and creates unless you edit it.

Snapshots stay until you delete them (choose one and press **Delete snapshot**). Those saved with SaveSlot 0.9 can
still be used. One saved by an older or a newer version with a different model format is shown as unreadable.

## Virtual foreign keys and columns

When a database has no foreign key where there is really a relationship, you can declare one that only
SaveSlot knows about. Right-click a table or view and choose **Virtual keys and columns…**, give the columns,
the table they point at (`table` or `schema.table`) and its columns, and press **Add key**. Use columns of
matching types, or the server refuses the navigation. Nothing is changed
in the database.

A virtual key works like a real one for **Go to referenced row**, **Show referencing rows** and join
completion, and is marked **virtual** there and on the Dependencies tab.

A **virtual column** is a name and one SQL expression over the table's columns, such as `price * quantity`,
giving one value per row. It appears in the table's data tab after the real columns, marked **virtual**; its
header tooltip shows the expression. It is read-only: you cannot edit, sort or filter on it, and export,
**Copy as SQL** and copy templates leave it out. CSV, JSON and the other plain copy formats include it.

If the server rejects the expression, the table shows the error; remove the column to get the rows back.
While a table has pending changes, a change to its virtual columns waits until you apply or discard them.

Keys and columns are saved per connection in `virtual.toml` in SaveSlot's configuration folder. If a table or
column they name no longer exists, the dialog says so.

## Diagrams

Right-click a schema, or a table, and choose **Show diagram**. A schema diagram shows all its tables. A table
diagram shows that table and the tables one foreign key away, in either direction. Each box lists the columns
with `PK`, `FK` and `U` markers and their types; `?` after a type means the column can be empty (NULL). Lines
use crow's-foot notation, and [virtual foreign keys](#virtual-foreign-keys-and-columns) are dashed.

- Drag the background to pan, turn the wheel to zoom, or click the small map in the corner. **Fit** shows
  everything.
- Drag a table to move it. SaveSlot remembers the arrangement for next time; **Re-layout** arranges it afresh.
- **All columns**, **Keys** and **Names** set the detail. While you pan or zoom far out, only names are drawn.
- **Related −/+** follows foreign keys further or less far. **Add table** takes `table` or `schema.table`;
  **Remove** takes away the selected table. Neither changes the database.
- **Open data** and **Structure** open the selected table.
- **Export** saves the diagram as SVG, PNG, Mermaid, PlantUML or DBML. A very large PNG is scaled down to 8192
  pixels. Mermaid allows only simple words for column names and types, so some are rewritten, with the real
  name as a comment.

Views are not shown, and partitions appear as their parent table. A table in another schema that references
yours may be missing; add it by name if you need it. Arrangements are saved in `diagrams.toml` in SaveSlot's
configuration folder.

## Renaming objects

Renaming a table, view, sequence or column in the database, together with every script that uses it, is not available as a dialog yet. What exists today: **Find usages** in the SQL editor shows what a rename would touch, and the table form renames tables and columns in the database. A script that names the old name must be edited by hand.

## Find usages and rename

Right-click a table, view, sequence or column and choose **Find usages / rename…** (Alt+F7 in the explorer). The dialog lists where the name is used in the open consoles and, if you type one, a folder of `.sql` files; resolved uses are ticked, uses that only look alike are listed unticked and never rewritten. Type a new name and **Preview rename** to see each change; untick any you want kept. **Change scripts** rewrites the ticked occurrences (every file or none; a file that changed since the search stops it) and **Rename in database** runs the `ALTER … RENAME` through the usual guards (read-only profiles refuse, production asks). They are separate on purpose. Not yet: rewriting PL/pgSQL bodies, and on CockroachDB recreating dependent views.
