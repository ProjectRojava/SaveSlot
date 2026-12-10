# Viewing table data

The **Data** view pages rows from the server as you scroll, so large tables open quickly. Only the visible window is held in memory.

- **Sort:** click a column header. Sorting happens on the server (`ORDER BY`).
- **Filter:** type a `WHERE` expression in the filter bar and press Enter; Esc reverts to the last applied filter. Invalid filters show the server's error and keep the previous rows.
- **Empty results:** an empty table says so and, when it can be edited, offers **Add a row**. A filter that matches nothing shows the filter and a **Clear filter** button.
- **Select and copy:** click or use Shift+arrows to select a range. Ctrl/Cmd+C copies it as tab-separated text, Ctrl/Cmd+Shift+C includes the headers.
- **Inspector:** long, multi-line, JSON and binary values open in the inspector (JSON can be formatted; binary shows a hex view).
- **Display:** NULL is shown distinctly from an empty string; numbers are right-aligned; long text is truncated in the cell but copied in full.
- **Refresh:** F5 reloads the current page window.

**Deep scrolling:** tables with a primary key (or CockroachDB's hidden `rowid`, or SQLite's `rowid`) are paged by key, so a page deep in a large table loads as fast as the first one, in either direction and with any sort. Rows added or removed while you scroll are not skipped or shown twice. Dragging the scrollbar far away loads the page you land on by position once, then continues by key from there. Row numbers there are counted from where you landed, so the status bar says **showing about …** (hover it for why): rows added or removed above since then can shift the numbers, but no row is skipped or repeated. Scrolling back near the top, or to the end of an exact count, makes them exact again. With an exact row count (**Count rows**), jumping to the end reads the last page directly.

Tables without a key, and SQLite tables keyed by a `BLOB` column, are paged by position, so very deep pages are slower there, especially on CockroachDB. To change data see [Editing data](editing-data.md).
