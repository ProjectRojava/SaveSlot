# SQL editor

Open a query tab with Ctrl/Cmd+T (or *SELECT * in new query tab* from the sidebar). Each tab is bound to one database.

- **Run statement:** Ctrl/Cmd+Enter runs the statement under the cursor (or the selection). **Run all:** Ctrl/Cmd+Shift+Enter runs the whole script, statement by statement.
- **Cancel:** Esc cancels a running query on the server.
- **Results:** each statement gets its own result (rows, affected count or error). Results are capped; a "truncated" footer says when. Errors show the message, SQLSTATE and the position in the editor.
- **History:** Ctrl/Cmd+H toggles the history list; see [Query history](query-history.md).
- Statements are split with SaveSlot's own lexer, so `;` inside strings, comments and `$$` bodies does not end a statement.
- After DDL (`CREATE`, `ALTER`, `DROP`) the sidebar schema is refreshed.
