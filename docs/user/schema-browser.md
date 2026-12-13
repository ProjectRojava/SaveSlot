# Schema browser

After you connect, the sidebar shows the server's databases and, inside the one you are in, its schemas, grouped by kind (tables, views, materialized views, foreign tables, sequences, functions, procedures, types and more). Each group shows how many objects it holds; empty groups are hidden.

SaveSlot reads a database's structure once and keeps a copy on disk. When you reopen a database the explorer is usable straight away from that copy, and a refresh in the background reads only the schemas that changed. A database row shows the progress ("Reading schema 3/9: sales") while that runs. If a refresh fails, the saved copy stays on screen and a notice says why.

- **Filter:** Ctrl/Cmd+F focuses the filter. Matching text is highlighted and the nodes above a match open by themselves. The × in the filter clears it. When nothing matches, the sidebar says so and offers **Clear filter**. Start with `kind:` and a kind to limit the result, for example `kind:table order` or `kind:view report` (`kind:mat` matches materialized views). The filter searches only databases that are open; a hint row says when others were skipped.
- **Refresh:** F5 re-reads the selected node's database. Running DDL (`CREATE`, `ALTER`, `DROP`) in a console updates the explorer by itself.
- **Navigate:** arrow keys move and expand/collapse, Enter opens the selected table or view.
- **Open:** a table opens in a tab with **Data** and **Structure** views. Right-click for *SELECT \* in new query tab*, *Export*, *Copy name*, *Copy qualified name*, *View source* and *Copy DDL*.
- **View source / Copy DDL:** *View source* (or a double-click on an object that is not a table or view) opens a read-only tab with the object's definition: the `CREATE` statement of a table or a type (enum, domain, composite, range), the body of a view, routine or trigger. Large schemas are read without these definitions; SaveSlot then reads the one you open from the server. Collations, operators, extensions and aggregates have no definition to show, and the tab says so. The tab can copy the text or open it in a new query tab. *Copy DDL* puts the same text on the clipboard.
- **Quick documentation:** Ctrl+Q shows a panel for the selected object: columns, keys, partitioning, comment, owner, for a type its values, attributes or subtype, for a domain its base type, default and checks, and for relations the row estimate and size. Press Ctrl+Q again or the close button to hide it.
- **Info tab:** a table's Info tab shows its owner, comment, when SaveSlot last read its structure, the row estimate and its sizes (table, indexes, total; on CockroachDB also the number of ranges). Sizes are read from the server each time the tab opens.
- **Dependencies:** *Dependencies* opens a tab with what the object depends on and what uses it, followed up to six levels deep, as lists or as a layered graph. Cycles are marked, not repeated.
- **Edit comment…:** shows the comment, the exact `COMMENT ON …` statement and a Run button. Nothing runs before Run; production connections also need the confirmation box. Not available on read-only connections or on engines without comments (SQLite).
- **Read at level:** a schema's context menu sets how much SaveSlot reads of it: names only, structure, or structure and sources. Large schemas default to names only. A lower level does not discard what is already stored.
- **Favorites:** *Add to or remove from favorites* pins an object to a Favorites group at the top of its database. Favorites are remembered per connection.
- **Badges:** a lock on a table means rows cannot be edited (no primary key or non-null unique constraint, or it is a view). See [Editing data](editing-data.md).
- **Row-level security:** a shield marks tables with row-level security turned on. Queries, and the data tab, see only the rows its policies allow, and a policy can refuse an edit.
- **Show all databases:** by default only the database you are in is listed (PostgreSQL and CockroachDB). **View options → All databases of the server** lists every database of the server; opening one starts its own session. The choice is remembered per connection.
- **View options** (the sliders button beside the filter): show all databases, system objects (system schemas, system databases and objects that belong to extensions) and empty groups, and sort by name or by kind. The button is highlighted while any option differs from the default.
- **Collapse all** (beside View options) closes everything except the databases.
- **Reading the tree:** each kind of object has its own icon and colour: tables blue, views purple, materialized views and foreign tables teal, sequences yellow, functions and procedures green. Groups and schemas stay grey. A key marks primary-key columns and a link marks foreign-key columns. Counts are shown in pills at the end of a row, and a column's type follows its name in grey. Guide lines on the left show which group and schema a row belongs to.
- **System databases** sit in a collapsed *System* folder once all databases are shown.
- **Find anything:** Ctrl/Cmd+N goes to an object, Ctrl/Cmd+K searches everywhere; see [Search and navigation](search-and-navigation.md).
- **Column comments:** *Edit comment…* is also on a column row and runs `COMMENT ON COLUMN …`.
- **Tabs:** Ctrl/Cmd+W closes a tab; Ctrl/Cmd+Shift+PageUp/PageDown moves it. Ctrl/Cmd+Shift+W disconnects (after you confirm), Ctrl/Cmd+R reconnects.

Partition levels are listed under their parent table on PostgreSQL. CockroachDB has no partition-inheritance metadata, so none are shown there.

## CockroachDB
- **Jobs:** the *Jobs* node under *Database objects* opens the server's job list (type, status, progress, description). Pause, resume and cancel ask for confirmation first. The list is read when the tab opens and on Refresh.
- **Regions and changefeeds** are listed under *Database objects*; a changefeed is also a job and can be paused or cancelled from the Jobs tab.
