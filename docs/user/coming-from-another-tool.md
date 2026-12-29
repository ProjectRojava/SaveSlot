# Coming from another tool

For people who know DataGrip, DBeaver, pgAdmin or Beekeeper Studio: how to bring your connections, and what is called differently here.

## Start

1. **Bring your connections.** With DataGrip, DBeaver or Beekeeper Studio, press **Import…** above the connection list. You see what was found and what does not come along before anything is saved. Passwords are never read; SaveSlot asks for each on the first connect. See [Importing connections](connections.md#importing-connections-from-another-tool).
   pgAdmin's servers cannot be imported. Press **New connection** and paste a URL such as `postgresql://user@host:5432/dbname`.
2. **Choose your keys.** **Settings → Keymap** has a **DataGrip** and a **VS Code** keymap, and you can change any shortcut. **F1** lists them all. See [Keymaps](customization.md#choose-a-keymap).
3. **Mark production.** Give those connections the *Prod* environment. SaveSlot then asks before risky statements, and a console does not commit by itself. See [Guard rails](guard-rails.md).

## What works differently everywhere

- **Edits to rows wait until you apply them.** Change as many cells as you like, then **Review & apply** shows the exact SQL and runs it in one transaction. If someone else changed a row in the meantime, SaveSlot says so and writes nothing.
- **A console has its own session and transaction.** Its toolbar shows the mode: Auto-commit, Manual or Smart. Smart reads directly and starts a transaction at the first statement that writes. See [Transactions](transactions.md).
- **Changes to tables and other objects** show their SQL before they run.
- **SSH tunnels do not exist yet.** Open the tunnel yourself (`ssh -L 5433:db:5432 jump-host`) and connect to `localhost:5433`. SOCKS5 and HTTP proxies work.
- **Only PostgreSQL, CockroachDB, MySQL, MariaDB and SQLite.**

## From DataGrip

| DataGrip | SaveSlot |
|---|---|
| Data source | Connection |
| Database Explorer | Explorer |
| Query console | Query console |
| Submit | **Review & apply** |
| Tx: Auto / Manual | Auto-commit, Manual or Smart on the console's toolbar |
| DDL data source | [DDL folder](connections.md#ddl-folders) |
| Project with attached folders | [Workspace](workspaces.md): one folder with your SQL files |
| Compare structure | [Compare schema…](schema-tools.md#comparing-schemas) |
| Data extractors | [Extractors](extractors.md), written as Jinja templates |
| Run configurations, external tools, live templates | The same names: [run configurations](workspaces.md#run-configurations), [external tools](customization.md#external-tools), [live templates](sql-editor.md#live-templates-and-postfix-completion) |
| Search Everywhere (Shift twice) | The same |

SaveSlot opens one connection at a time. **Disconnect** in the title bar takes you back to the list.

## From DBeaver

| DBeaver | SaveSlot |
|---|---|
| Database Navigator | Explorer |
| SQL Editor, SQL script | Query console, or a `.sql` file in a [workspace](workspaces.md) |
| Save, Cancel and Script under the grid | **Review & apply** and **Discard** |
| Transaction mode | The same three modes on the console's toolbar |
| Explain Execution Plan | [Explain](query-performance.md) |
| ER Diagram | [Diagrams](schema-tools.md#diagrams) |
| Data Transfer | [Export](exporting.md), [import](importing.md) and [copy tables](copying.md) |
| Dump and restore through native tools | [Dump and restore](dump-restore.md) |
| Generate SQL | [Generating SQL](schema-tools.md#generating-sql) |

DBeaver keeps user names encrypted with the passwords, so you type them once more during the import.

## From pgAdmin

| pgAdmin | SaveSlot |
|---|---|
| Server | Connection. It opens one database; **View options** in the explorer shows the others of the server |
| Object Explorer | Explorer |
| Query Tool | Query console |
| View/Edit Data | Double-click the table |
| Save Data Changes (F6) | **Review & apply** |
| Properties, SQL | **Structure** and **DDL** in the table's tab |
| Dashboard | **Activity**, **Locks** and **Top statements** under **Database objects**; see [Administration](administration.md) |
| Backup, Restore | [Dump and restore](dump-restore.md). SaveSlot does not bring `pg_dump` along, so install the PostgreSQL client tools |
| Schema Diff | [Compare schema…](schema-tools.md#comparing-schemas) |
| ERD Tool | [Diagrams](schema-tools.md#diagrams), which show what is in the database |
| Debugger | [Record a run](routines.md#record-a-run): run once, then step forwards and backwards. Nothing to install on the server |

There is no counterpart to pgAgent jobs, and SaveSlot is an app on your computer, not a website for a team.

## From Beekeeper Studio

| Beekeeper Studio | SaveSlot |
|---|---|
| Saved connection | Connection |
| Entity list | Explorer |
| Query tab, saved query | Query console, or a `.sql` file in a [workspace](workspaces.md) |
| Table data, **Apply** | Double-click the table, then **Review & apply** |
| Table structure | **Structure** in the table's tab. It shows the table; **Modify table…** changes it |
| Export | [Export](exporting.md) |

Queries saved in Beekeeper Studio do not come along. Save them there as `.sql` files and open their folder as a workspace.
