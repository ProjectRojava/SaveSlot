# Viewing table data

The **Data** view pages rows from the server as you scroll, so large tables open quickly. Only the visible window is held in memory.

- **Sort:** click a column header. Sorting happens on the server (`ORDER BY`).
- **Filter:** type a `WHERE` expression in the filter bar and press Enter; Esc reverts to the last applied filter. Invalid filters show the server's error and keep the previous rows.
- **Empty results:** an empty table says so and, when it can be edited, offers **Add a row**. A filter that matches nothing shows the filter and a **Clear filter** button.
- **Select and copy:** click or use Shift+arrows to select a range. Ctrl/Cmd+C copies it as tab-separated text, Ctrl/Cmd+Shift+C includes the headers.
- **Inspector:** long, multi-line, JSON and binary values open in the inspector (JSON can be formatted; binary shows a hex view).
- **Display:** NULL is shown distinctly from an empty string; numbers are right-aligned; long text is truncated in the cell but copied in full.
- **Refresh:** F5 reloads the current page window.

Very deep pages are slower on large tables (the viewer uses `OFFSET`), especially on CockroachDB. To change data see [Editing data](editing-data.md).
