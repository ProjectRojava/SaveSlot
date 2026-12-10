# Editing data

Open a table's **Data** tab. If the table can be edited, a toolbar shows **Row**, **Delete row** and the pending-change count. If not, a banner explains why
(no primary key or unique non-null constraint, a view, or a read-only connection).

## Making changes
- **Edit a cell:** double-click, press Enter / F2, or just start typing. Enter commits, Tab / Shift+Tab commit and move, Esc cancels. Clicking somewhere else in SaveSlot commits too; switching to another app leaves the editor open. Enter without a change changes nothing. While you edit, the status bar names the column and its type and lists these keys.
- **Value editor:** Shift+Enter on a cell opens it in the value editor; in the cell editor, Shift+Enter or the expand button carries what you typed there. Enter opens it straight away for JSON, XML, binary and enum columns and for long or multi-line values. Nothing is stored until you press **Save** (see [Value editors](#value-editors)).
- **NULL / DEFAULT:** right-click the cell (Ctrl+Shift+N sets NULL). A NULL cell opens with *NULL* as a grey placeholder; Enter without typing keeps the NULL. Otherwise an empty editor means an empty string, not NULL (to store an empty string in a NULL cell, use the value editor). DEFAULT is available on new rows.
- **Booleans:** Space or Enter cycles true → false → NULL; Shift+Enter offers the three as buttons.
- **Insert / delete:** Ctrl+Insert adds a row at the top; Ctrl+Delete marks the row for deletion (strike-through). Right-click → Revert cell / Revert row undoes a change.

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

The editors help you write the value; the server still checks it when you apply. A value it rejects stops the apply and names the cell.

## Applying
Press **Review & apply** (Ctrl+S). The dialog lists every change (before → after) and the exact SQL; **Copy as script** gives a runnable script with literal values.
On a connection tagged *production* you must tick a confirmation box first.

All changes run in **one transaction**: either everything is applied or nothing is.
- Each row is only changed if it still has the values you saw. If someone else changed it, nothing is applied, the row is highlighted and your edits stay so you can refresh and redo them.
- A value the database rejects (NOT NULL, CHECK, unique, type, foreign key) rolls everything back and marks the cell.
- If the server asks for a retry (CockroachDB serialization failures) SaveSlot retries automatically, up to 5 times; the success message tells you when it did.
- If the connection drops while committing, the outcome is *unknown*. SaveSlot does not retry; it reloads the table so you can check, and keeps your changes.

Sorting, filtering, refreshing, closing the tab, disconnecting or quitting with pending changes asks whether to discard them.
