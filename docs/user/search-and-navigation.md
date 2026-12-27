# Search and navigation

One search window finds objects, actions, settings and text inside sources. Open it from anywhere in a connected workspace; on macOS use Cmd instead of Ctrl.

| To | Press |
| --- | --- |
| Go to an object | Ctrl+N |
| Go to a file of the workspace | Ctrl+Shift+N |
| Go to a symbol in those files | Ctrl+Alt+Shift+N |
| Find an action | Ctrl+Shift+A |
| Search everywhere (all tabs) | Ctrl+K, or press Shift twice quickly |
| Search in view, routine and trigger sources | Ctrl+Shift+F |
| Go to the row a foreign-key cell references (data grid) | Ctrl+B, or Ctrl+click the value |
| Back to the previous tab | Ctrl+Alt+Left (Cmd+[ on macOS) |
| Forward | Ctrl+Alt+Right (Cmd+] on macOS) |
| Add or remove a bookmark | F11 |
| Bookmark with a digit or letter | Ctrl+F11 |
| Show bookmarks | Shift+F11 |

In the window, Up and Down move through the results, Enter opens the selected one, Tab and Shift+Tab switch between the tabs *All*, *Objects*, *Files*, *Symbols*, *Actions*, *Settings* and *Sources*, and Esc closes it.

This window searches names and source text. To find a value inside the rows of your tables, see [Search data](data-search.md).

In the data grid, the values of a foreign-key column (a virtual foreign key's too) are underlined links. Ctrl+click one (Cmd+click on macOS) to open the row it references; the tooltip names the table. A plain click only selects the cell, as everywhere else in the grid. If you changed the value and have not applied it yet, the link follows the value you see. NULL is not a link.

## Objects

Type part of a name. The best match is the one that is exactly your text, then names that start with it, then names where a word starts with it, then names that contain it, then names that contain your letters in order, starting at the beginning of a word (`ordit` finds `order_items`). Favorites and objects you opened recently come first among equally good matches. Matching letters are highlighted.

- `kind:view report` limits the result to one kind (`kind:` accepts the same words as the explorer filter).
- `sales.orders` limits it to the schema `sales`.
- Only databases whose structure SaveSlot has read are searched; objects in a schema read at *names only* are found by name.

Choosing a table or view opens its data; any other object opens its source. Either way the object is revealed in the explorer.

## Files and symbols

With a folder open as a [workspace](workspaces.md), SaveSlot reads it in the background and follows changes to it. Hidden files and folders, and links, are left out.

- *Files* matches any part of the path: `mosal` finds `reports/monthly_sales.sql`.
- *Symbols* matches what the `.sql` files declare: the objects they create, their `WITH` names and their statements. A file is read in the dialect of the data source it is mapped to.

If the folder cannot be watched (some network drives, or a system limit on watches), SaveSlot says so and checks for changes every few seconds instead.

## Sources

The *Sources* tab searches the text of views, materialized views, routines and triggers (case-insensitive) and lists the matching lines. Choosing a result opens the source tab at that line. Only objects whose source SaveSlot has read are searched; a note under the list says how many that is. Read a schema at *structure and sources* (context menu) to include it. Tables have no stored source and are not searched.

## Actions and settings

*Actions* lists every command with its shortcut; choosing one runs it. *Settings* finds an option by name and opens the settings window filtered to it.

## Back and forward

SaveSlot remembers the order in which you visited tabs. Back and Forward step through that order and skip tabs you have closed. Visiting a tab after going back drops the tabs that were ahead, like a browser.

## Find usages and rename

On a table, view or column in the SQL editor, press **Alt+Enter** and choose *Find usages of …*. The Output panel lists every use in the current script as `line:column [read|write|possible] text`.

To search further, right-click the object in the explorer and choose *Find usages / rename…*. It searches the open tabs, the views and routines of the database, and every `.sql` file of the open workspace (without a workspace, a folder you type). It shows how far it is, and *Cancel* stops it.

To rename, type the new name, choose *Preview rename*, untick what should stay, then *Change scripts*.

- Files are written all or none. If one changed since the search, nothing is written.
- A file open in a tab is changed in the tab, not on disk: save it when you are happy.
- Every file is kept in [local history](workspaces.md#local-history) before it is rewritten.
- Files mapped to another data source or database are not searched, because their names mean other tables. A file mapped to a schema is read with that schema.
- Views and routines in the database are listed but not changed here.
- Changing the scripts does not rename the object in the database: *Rename in database* does.

## Bookmarks

Press **F11** on a line, or on an object selected in the explorer, to bookmark it; **Ctrl+F11** gives a line a digit or letter. A bar in the margin marks a bookmarked line and follows it while you type. **Shift+F11** lists the bookmarks: click one to go there.

In a workspace, bookmarks are kept in `.saveslot/local/`, which Git ignores; otherwise in SaveSlot's config folder. The line's text is not stored. Closing a console removes its bookmarks. If another program changes a file while it is closed, its bookmarks keep their line numbers.
