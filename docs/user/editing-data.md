# Editing data

Open a table's **Data** tab. If the table can be edited, a toolbar shows **Row**, **Delete row** and the pending-change count. If not, a banner explains why
(no primary key or unique non-null constraint, a view, or a read-only connection).

## Making changes
- **Edit a cell:** double-click, press Enter / F2, or just start typing. Enter commits, Tab / Shift+Tab commit and move, Esc cancels.
- **NULL / DEFAULT:** right-click the cell (Ctrl+Shift+N sets NULL). An empty editor means an empty string, not NULL. DEFAULT is available on new rows.
- **Booleans:** Space cycles true → false → NULL. Long, multi-line and JSON values open the inspector, where you can format and validate JSON before saving.
- **Insert / delete:** Ctrl+Insert adds a row at the top; Ctrl+Delete marks the row for deletion (strike-through). Right-click → Revert cell / Revert row undoes a change.

Changed cells are tinted, new rows green, deleted rows struck through. **Nothing is sent to the server until you apply.**

## Applying
Press **Review & apply** (Ctrl+S). The dialog lists every change (before → after) and the exact SQL; **Copy as script** gives a runnable script with literal values.
On a connection tagged *production* you must tick a confirmation box first.

All changes run in **one transaction**: either everything is applied or nothing is.
- Each row is only changed if it still has the values you saw. If someone else changed it, nothing is applied, the row is highlighted and your edits stay so you can refresh and redo them.
- A value the database rejects (NOT NULL, CHECK, unique, type, foreign key) rolls everything back and marks the cell.
- If the server asks for a retry (CockroachDB serialization failures) SaveSlot retries automatically, up to 5 times; the success message tells you when it did.
- If the connection drops while committing, the outcome is *unknown*. SaveSlot does not retry; it reloads the table so you can check, and keeps your changes.

Sorting, filtering, refreshing, closing the tab, disconnecting or quitting with pending changes asks whether to discard them.
