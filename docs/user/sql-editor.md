# SQL editor

Open a query tab with Ctrl/Cmd+T (or *SELECT * in new query tab* from the sidebar). Each tab is bound to one database.

- **Run statement:** Ctrl/Cmd+Enter runs the statement under the cursor (or the selection). The cursor needs no `;` after its statement. On a blank line between two statements it runs the one before; on a comment or indentation directly above a statement, that statement; before the first statement, the first. **Run all:** Ctrl/Cmd+Shift+Enter runs the whole script, statement by statement.
- **Cancel:** Esc cancels a running query on the server.
- **Results:** each statement gets its own result tab (rows, affected count or error). Results are capped; a "truncated" footer says when. Errors show the message, SQLSTATE and the position in the editor.
- **Sort and filter results:** click a column header to sort. Sorting is by value, not text: numbers exactly (`10` after `9`, huge numerics included), dates and times chronologically, and the order follows the server where they differ (CockroachDB puts float `NaN` first). Text sorts by character code, which can differ from the database's collation. Right-click a cell for the same **Filter: …** items as in the data view; they filter the rows already fetched, without running the query again, and show as removable chips above the grid. **Quick filter on this column…** opens a small bar for that column: *contains* (ignoring case), *equals*, *from … to* (either end may be left empty; numbers and dates compare by value), *is NULL* or *is not NULL*. Results are never run again to sort or filter. When a result was cut off at the row limit, sorting and filtering only cover the rows fetched; to sort or filter the whole result, add `ORDER BY` or `WHERE` to the SQL.
- **Select, copy and aggregates:** select a range in a result as in the data view (click, Shift+click, drag, Shift+arrows); Ctrl/Cmd+C copies it as tab-separated text, and the line under the grid shows its count, sum, average and the other aggregates described in [Viewing table data](data-viewer.md). Sorting or filtering the result clears the selection. The buttons in the result's footer switch to the **Transposed**, **Record**, **Text** and **Tree** views described in [Viewing table data](data-viewer.md); in a result they show every row, or the selected rows. **Chart** shows the result as a line, area, bar, scatter or pie chart; see [Charts](charts.md). **Map** draws a result with a geometry column or latitude and longitude columns on a map beside the grid; see [Maps](maps.md).
- **Edit results:** results that come from one table and include its key can be edited in place and applied like a table's data; others say why not. See [Editing query results](editing-data.md#editing-query-results).
- **Compare results:** with a result shown, the compare button in the results strip compares it with another result of the console. Choose the other result and how rows are matched: **by key columns** (the columns both results share; `id` is picked when both have it) or **by position** (first row with first row). The comparison opens as a new result tab with the two results side by side: changed rows tinted with the changed cells highlighted, rows only on the left (removed) in red, rows only on the right (added) in green. The line at the top counts them ("3 changed, 1 added, 2 removed, 40 the same"); F7 and Shift+F7, or the arrow buttons, jump to the next and previous difference. Values are compared exactly as the server returned them, so `1.0` and `1.00` differ. If a key repeats, rows with that key are matched in order and the summary says how many repeated. Columns only one result has are shown but not compared.
- **Pin, rename, close:** with a result shown, the buttons at the right end of the results strip pin it (it stays when you run again; the new results open beside it), rename it, close the other results (pinned ones stay) or close it (a pinned one asks first). Hover a button to see what it does.
- **Output:** the last tab lists every statement you ran, with the time (UTC), duration, rows and outcome, across runs. Click an entry to jump to its statement; for an error, to the failing position. The eraser button at the right end of the strip empties it.
- **Schema:** the toolbar has a schema selector; choosing one runs `SET search_path` (PostgreSQL and CockroachDB) or `USE` (MySQL and MariaDB) for this console, and the editor resolves unqualified names against it. SQLite has no such selector.
- **Consoles** are named `console 1`, `console 2`, … and come back after a restart.
- **History:** Ctrl+Alt+H (Cmd+H on macOS) toggles the history list; see [Query history](query-history.md).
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
- **Format:** Ctrl/Cmd+Alt+L formats the selection, or the whole script when nothing is selected, as one undo step. Style comes from `code-style.toml` in the config folder; see [Formatting](formatting.md).
- **Query parameters:** see [Query parameters](query-parameters.md).

- **Colours by meaning:** tables, views, columns, aliases, with-queries, functions, parameters and keywords get their own colours. You can [choose them yourself](settings.md#sql-colours).
- **Hints:** the line under the editor shows the parameters of the function call you are typing (the current one stands out), or the column a value belongs to inside `INSERT … VALUES`. **Run options** (the sliders button in the toolbar) switches it off, and also holds the number of rows to fetch and *Stop on error*.
- **Go to declaration:** Ctrl/Cmd+B, or Ctrl/Cmd+click, on an alias or with-query selects where it is defined; on a table or view it opens it and shows it in the explorer. Ctrl+Q shows what the name is.
- **Inspections:** beyond errors, SaveSlot warns about code the server accepts but that is probably a mistake (a `DELETE` without `WHERE`, `= NULL`, a `NOT IN` over a nullable column, an unused alias, and more). See [Inspections](inspections.md) for the list and for turning each one up, down or off.
- **Quick fixes:** Alt+Enter (or Ctrl/Cmd+.) lists what can be done at the cursor: fix the finding, qualify an ambiguous column, add an alias, create a missing table or column (opens the table form), try a write inside a `BEGIN … ROLLBACK`, or suppress the inspection for this statement or file. A fix is applied together and nothing runs by itself.
- **Problems:** the **Problems** tab next to Output lists every underline, grouped by its id (`syntax`, `null-comparison`, …) with the worst group first; click one to jump to it.
- **Structure:** the **Structure** tab lists the statements of the script with their with-queries and subqueries, and marks the one the cursor is in; click to jump.
- **Folding:** multi-line statements, with-queries, subqueries, `$$ … $$` bodies and block comments can be folded from the gutter. Ctrl/Cmd+Alt+{ folds everything, Ctrl/Cmd+Alt+} unfolds it.
- **Editing commands:**

  | Keys | What it does |
  |---|---|
  | Alt+Up / Alt+Down | extend the selection to the enclosing clause, statement and finally the script; shrink it again |
  | Ctrl/Cmd+Alt+/ | comment or uncomment the lines |
  | Ctrl/Cmd+? (Shift+/ on a US keyboard) | wrap the selection in `/* … */`, or unwrap it |
  | Ctrl/Cmd+D | duplicate the line or selection |
  | Ctrl/Cmd+Alt+Shift+Up / Down | move the statement up or down |
  | Ctrl/Cmd+Shift+J | join lines |
  | Ctrl/Cmd+Shift+U | toggle upper and lower case (strings and quoted names keep their case) |
  | Ctrl/Cmd+Alt+Shift+U / L | upper-case / lower-case |
  | Ctrl/Cmd+Alt+I | run only the subquery or with-query under the cursor |

  All of them can be rebound in the settings.
- **Closing a console** that still holds a script asks first, because closing discards its saved text.

The completion list shows the kind of each entry in its detail text rather than an icon.

## JSON, refactorings and usages

**JSON in strings.** Where the editor can tell a string is JSON (`'…'::jsonb`, `CAST('…' AS json)`, an argument of `jsonb_*` functions, a value for a JSON column, the right side of `@>`, `<@`, `=`), it is checked and the error is underlined at its place inside the string, also when the string uses `''` or `E'\n'` escapes. Keys, strings and numbers are coloured. Strings for `jsonb_path_*`, `@?` and `@@` are checked as JSONPath on PostgreSQL.

**Refactorings.** Each one first keeps the script as it was in local history, under a label naming it. Press **Alt+Enter** on a name:

- *Rename alias / WITH query / WITH column* asks for the new name and rewrites every use. If the new name would collide with another source or change what the query returns, nothing changes and the reason is shown in the Output panel.
- *Introduce alias*, *Expand `*` to columns*, *Collapse columns to `*`*.
- *Extract subquery to WITH query* (not for subqueries that use the outer query) and *Inline WITH query* (not for `MATERIALIZED`, recursive or data-changing queries).

**Find usages.** **Alt+Enter** on a table, view or column offers *Find usages of …*: the Output panel lists each use in the current script with its line, marked read or write. Names the loaded model cannot resolve are listed as *possible* and are never changed by a rename. Other consoles, drafts and folders are not searched yet.

## Live templates and postfix completion

Type an abbreviation and accept the completion: `sel` (SELECT … FROM), `selw`, `ins`, `upd`, `del`, `cte`, `tx` at the start of a statement; `exists` and `case` inside one. The first placeholder is selected only where the editor supports it; otherwise the caret is placed on it. After a table name, type `.sel` or `.count` to turn `users` into `SELECT * FROM users`; after a column, `.isnull` or `.cast`; after a parenthesised query, `.exists`. Postfix items appear only where the name resolves.

Your own templates go in `templates/*.toml` in the config folder; one with the same abbreviation as a shipped one replaces it. Problems in a file are reported and the other templates still load. See `docs/user/settings.md`.

## Templates with Tab

Type a template's abbreviation (`sel`, `selw`, `ins`…) and press **Tab**: it expands and its first placeholder is selected; Tab moves to the next one. Where no template is spelled, Tab indents as before.
