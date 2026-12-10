# Viewing table data

The **Data** view pages rows from the server as you scroll, so large tables open quickly. Only the visible window is held in memory.

- **Sort:** click a column header. Sorting happens on the server (`ORDER BY`).
- **Filter:** type a `WHERE` expression in the filter bar and press Enter; Esc reverts to the last applied filter. Invalid filters show the server's error and keep the previous rows.
  - As you type, a list offers the table's columns, functions and keywords; press Down to pick one and Enter to insert it.
  - An unknown column or a syntax error is pointed out under the bar once you move past it. It is a hint from the schema SaveSlot has loaded: you can still apply the filter, and the server has the last word.
  - The clock button shows the table's **recent filters** (the last 20, kept between sessions); click one to apply it again.
- Sorting and filtering a table always run on the server, so they cover every row, not just the rows loaded so far.
- **Quick filter:** right-click a cell and choose **Quick filter on this column…**. A bar opens above the grid with *contains* (ignoring case), *equals*, *from … to* (inclusive; leave either end empty), *is NULL* and *is not NULL*. Type a value and press Enter or **Filter**. The condition is added to the chips and runs on the server, with values sent as parameters, like filter by value. On SQLite, *contains* ignores case for English letters only.
- **ORDER BY bar:** beside the filter, it shows how the grid is sorted, including sorts from clicking a column header. Type a list of columns, each optionally followed by `ASC` or `DESC` (`created_at DESC, id`), and press Enter to sort. It completes column names like the filter bar. Only plain columns can be used, because SaveSlot pages through the table by those columns; expressions such as `lower(email)` and `NULLS FIRST` are refused with a message and the sort stays as it was. Clear the bar and press Enter for the table's default order.
- **Filter by value:** right-click a cell and choose **Filter: equal to / not equal to / less than / greater than / starts with this value**, **is NULL**, **is not NULL**, or **any of the selected values** (select a block of cells in one column first). Each condition appears as a chip under the filter bar and is combined with the typed filter (all must match); click a chip to remove it, or **Clear value filters** in the menu. Filtering on a NULL cell's value means **is NULL**. Values are sent to the server as parameters, never pasted into SQL, and the conditions also apply to **Count rows** and to exports of the table. Like `<>` in SQL, "not equal" leaves out rows where the column is NULL.
- **Follow foreign keys:**
  - **Go to referenced row** (Ctrl/Cmd+B, or right-click a foreign-key cell): opens the referenced table showing just that row. A NULL key has no row to go to, and SaveSlot says so. Composite keys work too.
  - **Show referencing rows…** (right-click any row of a table that other tables point at): pick one of the keys pointing here. The table name opens those rows in a tab; **Show below** opens a **detail split** under the grid that follows the selected row. Its **Open in tab** and **Close** buttons are in its header.
  - Navigation shows the other table's rows as value-filter chips, so you can widen the view by removing them. The table's open tab is reused unless **Foreign-key navigation opens a new tab** is on in Settings. A navigated tab has a **← Back to …** button, and the usual Back shortcut (Ctrl+Alt+Left, Cmd+[ on macOS) works as well.
  - With unsaved edits, Go to referenced row follows the value you see, and referencing rows are found by the saved value.
- **Empty results:** an empty table says so and, when it can be edited, offers **Add a row**. A filter that matches nothing shows the filter and a **Clear filter** button.
- **Select and copy:** click or use Shift+arrows to select a range. Ctrl/Cmd+C copies it as tab-separated text, Ctrl/Cmd+Shift+C includes the headers.
- **Inspector:** long, multi-line, JSON and binary values open in the inspector (JSON can be formatted; binary shows a hex view).
- **Display:** NULL is shown distinctly from an empty string; numbers are right-aligned; long text is truncated in the cell but copied in full.
- **Refresh:** F5 reloads the current page window.

**Deep scrolling:** tables with a primary key (or CockroachDB's hidden `rowid`, or SQLite's `rowid`) are paged by key, so a page deep in a large table loads as fast as the first one, in either direction and with any sort. Rows added or removed while you scroll are not skipped or shown twice. Dragging the scrollbar far away loads the page you land on by position once, then continues by key from there. Row numbers there are counted from where you landed, so the status bar says **showing about …** (hover it for why): rows added or removed above since then can shift the numbers, but no row is skipped or repeated. Scrolling back near the top, or to the end of an exact count, makes them exact again. With an exact row count (**Count rows**), jumping to the end reads the last page directly.

Tables without a key, and SQLite tables keyed by a `BLOB` column, are paged by position, so very deep pages are slower there, especially on CockroachDB. To change data see [Editing data](editing-data.md).
