# The SaveSlot window

## Splash screen

When SaveSlot starts, it plays its splash: the stack of slots lights up, the name spells out and *PRESS START* blinks, with the author's name and email and the version underneath. After about 5 seconds the connections appear by themselves; press any key or click to skip it. Turn it off with **Settings → Appearance → Splash screen**.

## Animations

Small pixel-art animations show what SaveSlot is doing: the cursor stepping through the slots while something loads, signal bars while connecting, a block dropping into the slot while changes are applied and a check when they are saved, a block moving between two stacks while background tasks run, an empty slot where there is nothing to show, and a shake when something failed. They change only a few times a second. **Settings → Appearance → Reduce motion** shows them as still pictures.

## Connections

The first screen lists your saved connections, grouped in folders. Type in **Search connections** to filter by name, address, file or folder; Up and Down move through the list. Each row shows which server it reached last time (*CockroachDB v26.2.11*) and how long ago you last connected, with that database's icon in its brand colours: an elephant for PostgreSQL, a cockroach for CockroachDB, a feather for SQLite, a dolphin for MySQL and a seal for MariaDB. The same icons appear in the connection form, the explorer and the status bar. A line under the list reminds you how to connect: double-click a row or press Enter. **Import…** brings over connections from DBeaver, DataGrip and Beekeeper Studio; see [Connections](connections.md#importing-connections-from-another-tool).

The panel on the right shows the selected connection, wider on large windows. Under its name and server version, a production connection notes that SaveSlot asks you to confirm before it writes there, and a read-only one that writes are refused. Its buttons are **Connect** (or double-click the row, or press Enter) and **Edit**, then icons for **Duplicate**, **Copy connection string** and **Delete**. The details below are grouped: **Server** (host, port, database), **Access** (user, how it signs in, TLS mode, route: direct or a proxy) and **Activity** (when you last connected, folder); a SQLite connection shows its **File** instead. The shortcuts are listed at the bottom. Right-click a row for the same actions plus Move to folder. **New connection** and **Edit** open the form in a dialog over the list (see [Connections](connections.md#creating-a-connection)); the folder-plus button creates a folder.

Each folder has its own colour (or its environment colour, if you set one), and lines run from it down to everything inside, sub-folders included. The **+** and folder buttons on a folder add a connection or sub-folder there. To move a connection or folder, drag it onto a folder (or onto a connection that is in it); drag it to the empty space below the list to take it out of all folders.

A coloured stripe and badge mark the environment (dev, staging, prod); a lock marks read-only connections.

## While connected

Red marks what takes something away: close, delete, remove, discard, roll back, clear and stop buttons, and the confirm button of a prompt that throws work away.

- **Title bar:** the connection (with its environment colour and a *Read-only* badge when it is one), the database picker, then **Run** with the [run configurations](workspaces.md#run-configurations) and buttons for **Search everywhere**, **New query console**, **Keyboard shortcuts**, **Light / dark mode**, **Settings** and **Disconnect** (in red; it asks before closing the connection). Hover any button to see what it does and its shortcut.
- **Explorer** (left): the databases, schemas and objects. The filter box narrows the tree; next to it, **View options** shows all databases, system objects and empty groups and sorts by name or kind, **Collapse all** closes everything but the databases, and the last button reloads. See [Schema browser](schema-browser.md).
- **Tabs:** tables open with a grid icon, consoles with a terminal icon. A dot on a tab means unapplied edits or an open transaction. With no tab open, the middle shows the main shortcuts.
- **Status bar** (bottom): its background has a tint of the database's brand colour, so you can tell a MySQL window from a PostgreSQL one. Hover any part for what it means. From the left:
  - **Environment:** a coloured block (*PRODUCTION*, *STAGING*, *DEVELOPMENT*, or the connection's name for a custom colour). The bar's top edge carries the same colour.
  - **Connection:** a dot and the round trip to the server (*38 ms*), measured with an empty statement that touches no data when you connect or reconnect. Click it to measure again. Nothing is sent on a timer, so an idle connection stays idle (a serverless cluster can scale down). The dot is green under 150 ms, yellow under 500 ms and red above. When the connection is lost it reads **Disconnected** in red; click it to reconnect. A SQLite file shows *Local file*.
  - **Server:** engine and version (hover for the full version text), then user and database (or the file), then the TLS state: a green shield when the certificate was verified, yellow when encrypted without verification, red when not encrypted.
  - On the right, things that need attention: **Transaction open** when a console has an uncommitted transaction, **N unapplied changes** for edits not yet written to the database (click either to go to the tab), and **Read-only**.
  - **Last action:** a clock, your last action and the time it spent in the database (*Open public.orders · 412 ms*). One action is everything a click sets off. Opening a table, for example, connects its session, reads the columns, describes the table, estimates the rows and loads the first pages, and the time shown is the sum of those steps. Each step is timed from when the database starts on it, so steps that wait in line behind each other are not counted twice. Scrolling, sorting, filtering, refreshing, applying changes, running a statement or script, Explain, connecting, loading the object tree, the dialogs that change objects, exports, imports and dumps are actions too. Page loads that follow each other within half a second are one **Scroll**.
  - Click the item for the last 200 actions, newest first. Each action shows its total like a run timer, with the connection, the time it finished and how many steps it took underneath. The newest action is open, showing its steps. Clicking any action opens or closes it.
  - Each step has a plain name (*Read columns*, *Check editable*, *Estimate rows*, *Describe table*, *Read DDL*, *Rows 1–500*, *Statement 2 of 3*) and a bar showing its share of the action's time. The slowest step's bar is gold and marked **★ slowest**. Steps that have no name yet show what kind of work they were (*Query · SELECT*).
  - A slow time (a second or more) is amber. A failed step's bar and time are red, with ✕. An action keeps its first 100 steps, and the rest still count in its total ("and 40 more steps"). The panel narrows to fit a small window, and the times always stay in view.
  - Work SaveSlot does on its own (latency checks, the timed schema re-check, the administration tab's auto-refresh) is listed in grey on its own lines but never replaces the item. The list is kept in memory only: **Clear** empties it, and it is gone when you quit. No SQL text or values are kept.
  - **CPU and memory:** how much of the processor (as a share of the whole machine) and memory SaveSlot itself is using, updated every 2 seconds. The database server's use is not included. Hover for the number of cores.
  - Then **Background tasks** (with progress, and the moving-data animation, while something runs) and the number of **sessions** (click for Services).

Notices appear in the lower right corner. Warnings and errors stay until you close them, or until you disconnect.

## Query consoles

The toolbar reads left to right: **Run** (the statement at the caret), run the whole script, cancel · database and schema · the **transaction** button (mode and isolation level, see [Transactions](transactions.md)) and, while a transaction is open, **Commit**, **Roll back** and savepoints · on the right **Run options** (rows to fetch, *Stop on error*, hints under the editor), **Format SQL** and **Query history**.

Under the editor, the results strip holds one tab per result, then **Output**, **Problems** and **Structure** (with counts). The footer under a result shows rows and time and has the view buttons (Grid, Transposed, Record, Text, Tree, **Chart** and, for results with a location, **Map**), *Copy as CSV*, *Copy as JSON* and *Export…*. See [SQL editor](sql-editor.md), [Charts](charts.md) and [Maps](maps.md).

## Tables

A table tab has **Data**, **Structure**, **DDL** and **Info** tabs. In Data, the filter box takes a `WHERE` condition; the clock button shows recent filters. The second row adds and deletes rows and, once you have edits, shows how many are pending with **Discard** and **Review & apply**. The footer shows the total rows, how many are loaded and being fetched, the rows on screen and the time of the last fetch, and has buttons to count rows exactly and show hidden columns. See [Data viewer](data-viewer.md) and [Editing data](editing-data.md).

## Questions

Before it deletes, discards or disconnects, SaveSlot asks. **Cancel** has the focus, so Enter cancels, as Escape does. To confirm with the keyboard, press Tab and then Enter. In a question with a text field, Enter in the field confirms.

## Size and colours

Settings → Appearance picks the theme for light and dark mode, the pastel hue and the interface scale (100–200 %). The interface is sized for a dense desktop tool (14 px text at 100 %); raise the scale if you prefer larger text.
