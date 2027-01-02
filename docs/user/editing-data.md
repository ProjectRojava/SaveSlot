# Editing data

Open a table's **Data** tab. If the table can be edited, a toolbar shows **Row**, **Delete row** and the pending-change count. If not, a banner explains why
(no primary key or unique non-null constraint, a view, or a read-only connection).

## Making changes
- **Edit a cell:** double-click, press Enter / F2, or just start typing. Enter commits, Tab / Shift+Tab commit and move, Esc cancels. Clicking somewhere else in SaveSlot commits too; switching to another app leaves the editor open. Enter without a change changes nothing. While you edit, the status bar names the column and its type and lists these keys.
- **Value editor:** Shift+Enter on a cell opens it in the value editor; in the cell editor, Shift+Enter or the expand button carries what you typed there. Enter opens it straight away for JSON, XML, binary and enum columns, for DuckDB lists, structs and maps, and for long or multi-line values. Nothing is stored until you press **Save** (see [Value editors](#value-editors)).
- **NULL / DEFAULT:** right-click the cell (Ctrl+Shift+N sets NULL). A NULL cell opens with *NULL* as a grey placeholder; Enter without typing keeps the NULL. Otherwise an empty editor means an empty string, not NULL (to store an empty string in a NULL cell, use the value editor). DEFAULT is available on new rows.
- **Booleans:** Space or Enter cycles true → false → NULL; Shift+Enter offers the three as buttons.
- **Insert / delete:** Ctrl+Insert adds a row at the top; Ctrl+Delete marks the selected rows for deletion (strike-through; again un-marks them). Right-click → Revert cell / Revert row undoes a change in the selected cells or rows.

## Editing many cells at once
Select a range (drag, Shift+click or Shift+arrows), then:

- **Set value…** (right-click): one value for every selected cell. **Set NULL** (Ctrl+Shift+N) and **Set DEFAULT** work on the whole selection too.
- **Fill down** (Ctrl+D): copies the top row of the selection into the rows below it. With a single row selected, it copies the row above.
- **Clone row** (right-click): a new row with the same values, except the key, identity and generated columns, which are left to their defaults.
- **Paste** (Ctrl+V): pastes copied cells (from SaveSlot or a spreadsheet: tab-separated, or CSV) starting at the selected cell. A single value fills the whole selection. A block that does not fit below or to the right of the selection is refused.
- **Paste as new rows** (Ctrl+Shift+V): every pasted line becomes a new row. If the first line names columns, or the number of pasted columns differs from the table's, a dialog lets you choose the column each pasted column goes into (or skip it) before the rows are added.

In pasted text an empty field means NULL; `""` (an empty quoted field) means an empty string. If any cell of a bulk operation is refused (for example NULL in a NOT NULL column), nothing changes and the message names the cell. As always, nothing is written until you apply.

## Auto-submit
Turn on **Auto-submit** in the editing toolbar to apply each row change as soon as you finish it, each in its own transaction, without the review step: an edited or deleted row right away, a new row when you move to another row. The status bar shows *Auto-submit* while it is on.

- It is off when a table opens. On a connection tagged *production* SaveSlot asks before turning it on; on read-only connections it is not available.
- A change the server rejects stays pending and marked; it is tried again only after you edit it (or use Review & apply). If the connection fails at the moment of commit, auto-submit turns off and SaveSlot reloads the table, so the change is never applied twice.

Changed cells are tinted, new rows green, deleted rows struck through. **Nothing is sent to the server until you apply.**

## Value editors
The value editor suits the column's type. Every editor has **Set NULL**, **Cancel** and **Save**; Save puts the value in the pending changes like an edit in the cell.

- **Text:** wraps long lines (toggle **Wrap lines**) and counts lines and characters.
- **JSON:** **Format** indents the value, **Validate** checks it, and the path of the value at the cursor shows above the text (for example `$.items[2].name`). `jsonb` columns store the value in the server's own layout whatever the formatting; `json` columns keep yours.
- **XML:** **Format** indents the elements; **Validate** checks that tags nest and that there is one root element, and names the line and column where they don't.
- **Binary** (`bytea`, `BYTES`, SQLite BLOB): shows the size and a hex dump with offsets (the first 64 KiB), and a preview when the value is a PNG, JPEG, GIF or WebP image. **Load from file…** replaces the value with a file's contents; **Save to file…** writes the value to a file.
- **Arrays** (one dimension): one line per element. Edit an element in place, move it up or down, remove it, mark it **NULL**, or **Add element**. Arrays with several dimensions or explicit bounds open as text.
- **Dates and timestamps:** pick a day in the calendar to replace the date part; the time and time zone you typed are kept. You can also type the value.
- **Enums:** a list of the type's values in their declared order. The list is read when the table opens; reopen the tab to see values added since.
- **Booleans:** true, false or NULL.
- **DuckDB lists, arrays, structs and maps:** type the value as DuckDB writes it, such as `[1, 2]` or `{'a': 1}`. **Save** asks DuckDB to read it first; if it cannot, the editor stays open with DuckDB's reason. DuckDB fills a missing struct field with NULL and converts what it can (`1.5` in a list of integers becomes `2`). Pasted and filled values are not checked until you apply.
- **MySQL and MariaDB `ENUM`:** a list of the labels, read from the column's type. **`SET`:** one button per label, written as `a,b` in declared order. **`BIT(n)`:** type a whole number or a bit string like `b'101'`; a value that does not fit in `n` bits is refused. See [MySQL and MariaDB](mysql-mariadb.md#value-editors).

The editors help you write the value; the server still checks it when you apply. A value it rejects stops the apply and names the cell.

## Applying
Press **Review & apply** (Ctrl+S). The dialog lists every change (before → after) and the exact SQL; **Copy as script** gives a runnable script with literal values.
On a connection tagged *production* you must tick a confirmation box first.

All changes run in **one transaction**: either everything is applied or nothing is.
- Each row is only changed if it still has the values you saw. If someone else changed it, nothing is applied, the row is highlighted and your edits stay so you can refresh and redo them.
- A value the database rejects (NOT NULL, CHECK, unique, type, foreign key) rolls everything back and marks the cell.
- If the server asks for a retry (CockroachDB serialization failures, or a MySQL or MariaDB deadlock or lock wait) SaveSlot retries automatically, up to 5 times; the success message tells you when it did.
- On MySQL and MariaDB the check compares the bytes of what you edited, so a change of only a letter's case or a trailing space by someone else is a conflict too, and a new row shows the key the server generated. See [MySQL and MariaDB](mysql-mariadb.md#how-changes-are-checked-and-applied).
- If the connection drops while committing, the outcome is *unknown*. SaveSlot does not retry; it reloads the table so you can check, and keeps your changes.

Sorting, filtering, refreshing, closing the tab, disconnecting or quitting with pending changes asks whether to discard them.

## Editing query results
The rows of a query in a console can be edited too, when each result row is one row of one table: for example `SELECT id, email FROM users WHERE created_at > now() - interval '1 day'`. After a run, a line above each result says whether it can be edited.

- **Editable** results name the table and its key. Double-click a cell (or right-click → **Edit cell…**) to change it in the value editor; right-click also offers **Set NULL**, **Revert** and **Delete row / restore row**. Columns that are expressions (`upper(name)`, `price * 2`) and a column shown a second time are read-only. New rows are added in the table's own Data tab.
- **Read-only** results say why: the query joins tables, groups rows (`GROUP BY`, `HAVING`, `DISTINCT`, aggregates), combines results (`UNION`, `INTERSECT`, `EXCEPT`), reads from a subquery, `WITH` query, function or `VALUES`, the table has no primary or unique key, or the result leaves out a key column (add it to the `SELECT` list). Results on read-only connections are never editable. On DuckDB every query result is read-only, because DuckDB does not say which table a column comes from; edit the rows in the table's Data tab.

Changes are pending until you press **Review and apply…** in that line; **Discard** drops them. Applying works exactly as in a table: the same review dialog and SQL, one transaction, the same checks that each row still has the values you saw. Afterwards the query runs again so the result shows what is stored now.

- Applying runs its own transaction on the console's connection, so it is refused while the console has a transaction open: commit or roll back first.
- A result with unapplied changes stays open when you run again (like a pinned result). Closing the console, disconnecting or quitting asks before the changes are lost.
- If the query has parameters, running it again after applying fails (the Output panel says the changes were applied); run it yourself to see the new values.

