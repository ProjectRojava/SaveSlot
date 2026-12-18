# Search and navigation

One search window finds objects, actions, settings and text inside sources. Open it from anywhere in a connected workspace; on macOS use Cmd instead of Ctrl.

| To | Press |
| --- | --- |
| Go to an object | Ctrl+N |
| Find an action | Ctrl+Shift+A |
| Search everywhere (all tabs) | Ctrl+K, or press Shift twice quickly |
| Search in view, routine and trigger sources | Ctrl+Shift+F |
| Go to the row a foreign-key cell references (data grid) | Ctrl+B |
| Back to the previous tab | Ctrl+Alt+Left (Cmd+[ on macOS) |
| Forward | Ctrl+Alt+Right (Cmd+] on macOS) |

In the window, Up and Down move through the results, Enter opens the selected one, Tab and Shift+Tab switch between the tabs *All*, *Objects*, *Actions*, *Settings* and *Sources*, and Esc closes it.

This window searches names and source text. To find a value inside the rows of your tables, see [Search data](data-search.md).

## Objects

Type part of a name. The best match is the one that is exactly your text, then names that start with it, then names where a word starts with it, then names that contain it, then names that contain your letters in order (`ordit` finds `order_items`). Favorites and objects you opened recently come first among equally good matches. Matching letters are highlighted.

- `kind:view report` limits the result to one kind (`kind:` accepts the same words as the explorer filter).
- `sales.orders` limits it to the schema `sales`.
- Only databases whose structure SaveSlot has read are searched; objects in a schema read at *names only* are found by name.

Choosing a table or view opens its data; any other object opens its source. Either way the object is revealed in the explorer.

## Sources

The *Sources* tab searches the text of views, materialized views, routines and triggers (case-insensitive) and lists the matching lines. Choosing a result opens the source tab at that line. Only objects whose source SaveSlot has read are searched; a note under the list says how many that is. Read a schema at *structure and sources* (context menu) to include it. Tables have no stored source and are not searched.

## Actions and settings

*Actions* lists every command with its shortcut; choosing one runs it. *Settings* finds an option by name and opens the settings window filtered to it.

## Back and forward

SaveSlot remembers the order in which you visited tabs. Back and Forward step through that order and skip tabs you have closed. Visiting a tab after going back drops the tabs that were ahead, like a browser.

## Find usages

On a table, view or column in the SQL editor, press **Alt+Enter** and choose *Find usages of …*. The Output panel lists every use in the current script as `line:column [read|write|possible] text`. Searching other consoles, saved drafts, view and routine sources and a folder of `.sql` files is planned and not available yet.
