# SQL editor

Open a query tab with Ctrl/Cmd+T (or *SELECT * in new query tab* from the sidebar). Each tab is bound to one database.

- **Run statement:** Ctrl/Cmd+Enter runs the statement under the cursor (or the selection). **Run all:** Ctrl/Cmd+Shift+Enter runs the whole script, statement by statement.
- **Cancel:** Esc cancels a running query on the server.
- **Results:** each statement gets its own result (rows, affected count or error). Results are capped; a "truncated" footer says when. Errors show the message, SQLSTATE and the position in the editor.
- **History:** Ctrl/Cmd+H toggles the history list; see [Query history](query-history.md).
- Statements are split with SaveSlot's own lexer, so `;` inside strings, comments and `$$` bodies does not end a statement.
- **Transactions:** each console has a mode (Auto-commit, Manual, Smart), an isolation level and savepoints; see [Transactions](transactions.md).
- **History:** filter by result (any / succeeded / failed / cancelled) and by connection; search matches any part of the SQL. History is kept in `saveslot.db` and trimmed by count and (optionally) age.
- **Your consoles come back:** the text and cursor of every console are saved as you type. After a crash, a kill or a normal quit, opening the same connection reopens them. Closing a console yourself discards its saved text.
- After DDL (`CREATE`, `ALTER`, `DROP`) the sidebar schema is refreshed.

## Understanding your SQL

The editor reads your script as you type (after a short pause) and checks it against the objects SaveSlot has loaded for the database.

- **Underlines:** syntax errors, tables and columns that do not exist, and ambiguous columns are underlined; hover to read the message. A name SaveSlot has not loaded yet is never flagged. Query parameters (`:id`, `${var}`) are not flagged either.
- **Completion:** keywords, schemas, tables, columns, functions and joins appear as you type an identifier or after `.`. Ctrl/Cmd+Space opens the list on demand. After `JOIN` it proposes the join from foreign keys.
- **Hover:** shows what a table, view, column, alias or CTE is.
- **Format:** Alt+L formats the selection, or the whole script when nothing is selected, as one undo step. Style comes from `code-style.toml` in the config folder; see [Formatting](formatting.md).
- **Query parameters:** see [Query parameters](query-parameters.md).

Not available yet: highlighting by meaning, parameter info while typing a function call, go to declaration, a Problems list, a structure outline, folding, and extend selection. The completion list shows the kind of each entry in its detail text rather than an icon.
