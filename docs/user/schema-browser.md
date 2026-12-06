# Schema browser

After you connect, the sidebar shows the server's databases and, inside the one you are in, its schemas, grouped by kind (tables, views, materialized views, foreign tables, sequences, functions, procedures, types and more). Each group shows how many objects it holds; empty groups are hidden.

SaveSlot reads a database's structure once and keeps a copy on disk. When you reopen a database the explorer is usable straight away from that copy, and a refresh in the background reads only the schemas that changed. A database row shows the progress ("Reading schema 3/9: sales") while that runs. If a refresh fails, the saved copy stays on screen and a notice says why.

- **Filter:** Ctrl/Cmd+F focuses the filter. Matching text is highlighted and the nodes above a match open by themselves. Start with `kind:` and a kind to limit the result, for example `kind:table order` or `kind:view report` (`kind:mat` matches materialized views). The filter searches only databases that are open; a hint row says when others were skipped.
- **Refresh:** F5 re-reads the selected node's database. Running DDL (`CREATE`, `ALTER`, `DROP`) in a console updates the explorer by itself.
- **Navigate:** arrow keys move and expand/collapse, Enter opens the selected table or view.
- **Open:** a table opens in a tab with **Data** and **Structure** views. Right-click for *SELECT \* in new query tab*, *Export*, *Copy name*, *Copy qualified name*, *View source* and *Copy DDL*.
- **View source / Copy DDL:** *View source* opens a read-only tab with the object's definition: the `CREATE` statement of a table, the body of a view, routine or trigger. The tab can copy the text or open it in a new query tab. *Copy DDL* puts the same text on the clipboard.
- **Favorites:** *Add to or remove from favorites* pins an object to a Favorites group at the top of its database. Favorites are remembered per connection.
- **Badges:** a lock on a table means rows cannot be edited (no primary key or non-null unique constraint, or it is a view). See [Editing data](editing-data.md).
- **View options** (buttons beside the filter): show system objects (system schemas, system databases and objects that belong to extensions), show empty groups, and sort by kind instead of by name.
- **Databases:** other databases of the server are listed under the one you are in; expanding one opens its own session. System databases sit in a collapsed *System* folder.
- **Tabs:** Ctrl/Cmd+W closes a tab; Ctrl/Cmd+Shift+PageUp/PageDown moves it. Ctrl/Cmd+Shift+W disconnects, Ctrl/Cmd+R reconnects.

Partition levels are listed under their parent table on PostgreSQL. CockroachDB has no partition-inheritance metadata, so none are shown there.
