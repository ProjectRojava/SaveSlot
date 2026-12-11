# The SaveSlot window

## Connections

The first screen lists your saved connections, grouped in folders. Type in **Search connections** to filter by name, address, file or folder; Up and Down move through the list. Each row shows how long ago you last connected.

The panel on the right shows the selected connection: host, port, database, user, how it signs in, TLS mode, route (direct or a proxy), folder, when you last connected and which server it reached that time (*CockroachDB v25.4.1*). Its buttons are **Connect** (or double-click the row, or press Enter), **Edit**, **Duplicate** and **Delete**, with their shortcuts listed underneath. Right-click a row for the same actions plus Move to folder. **New connection** and **Edit** open the form in a dialog over the list (see [Connections](connections.md#creating-a-connection)); the folder-plus button creates a folder.

A coloured stripe and badge mark the environment (dev, staging, prod); a lock marks read-only connections.

## While connected

- **Title bar:** the connection (with its environment colour and a *Read-only* badge when it is one), the database picker, then buttons for **Search everywhere**, **New query console**, **Keyboard shortcuts**, **Light / dark mode**, **Settings** and **Disconnect** (in red; it asks before closing the connection). Hover any button to see what it does and its shortcut.
- **Explorer** (left): the databases, schemas and objects. The filter box narrows the tree; the buttons next to it show all databases, system objects and empty groups, sort by kind, and reload.
- **Tabs:** tables open with a grid icon, consoles with a terminal icon. A dot on a tab means unapplied edits or an open transaction. The **+** at the end of the strip opens a new console. With no tab open, the middle shows the main shortcuts.
- **Status bar** (bottom): environment, engine and version, user and database (or the file), the TLS state, the number of sessions, background tasks and the read-only state. Its top edge carries the environment colour.

## Query consoles

The toolbar reads left to right: **Run** (the statement at the caret), run the whole script, cancel · database and schema · the **transaction** button (mode and isolation level, see [Transactions](transactions.md)) and, while a transaction is open, **Commit**, **Roll back** and savepoints · on the right **Run options** (rows to fetch, *Stop on error*, hints under the editor), **Format SQL** and **Query history**.

Under the editor, the results strip holds one tab per result, then **Output**, **Problems** and **Structure** (with counts). The footer under a result shows rows and time and has the view buttons (Grid, Transposed, Record, Text, Tree, **Chart** and, for results with a location, **Map**), *Copy as CSV*, *Copy as JSON* and *Export…*. See [SQL editor](sql-editor.md), [Charts](charts.md) and [Maps](maps.md).

## Tables

A table tab has **Data**, **Structure**, **DDL** and **Info** tabs. In Data, the filter box takes a `WHERE` condition; the clock button shows recent filters. The second row adds and deletes rows and, once you have edits, shows how many are pending with **Discard** and **Review & apply**. The footer shows the total rows, how many are loaded and being fetched, the rows on screen and the time of the last fetch, and has buttons to count rows exactly and show hidden columns. See [Data viewer](data-viewer.md) and [Editing data](editing-data.md).

## Size and colours

Settings → General picks the theme for light and dark mode, the pastel hue and the interface scale (100–200 %). The interface is sized for a dense desktop tool (14 px text at 100 %); raise the scale if you prefer larger text.
