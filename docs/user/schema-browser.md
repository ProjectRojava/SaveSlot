# Schema browser

After you connect, the sidebar shows the server's databases, schemas and relations (tables, views, materialized views, foreign tables, sequences). Expanding a node loads it on demand.

- **Filter:** Ctrl/Cmd+F focuses the sidebar filter. **Refresh:** F5 reloads the schema.
- **Navigate:** arrow keys move and expand/collapse, Enter opens the selected relation.
- **Open:** a table opens in a tab with **Data** and **Structure** views. Right-click for *SELECT * in new query tab* (opens a SQL tab with `SELECT * … LIMIT 100`).
- **Lock badge:** a lock on a table means rows cannot be edited (no primary key or non-null unique constraint, or it is a view). See [Editing data](editing-data.md).
- **Databases:** switch the active database from the selector above the tree.
- **Tabs:** Ctrl/Cmd+W closes a tab; Ctrl/Cmd+Shift+PageUp/PageDown moves it. Ctrl/Cmd+Shift+W disconnects, Ctrl/Cmd+R reconnects.

CockroachDB has no partition-inheritance metadata, so partition levels shown for PostgreSQL are absent there.
