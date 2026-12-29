# Customization

This page is about [keymaps](#choose-a-keymap), [external tools](#external-tools) and [taking your settings to another computer](#export-and-import-settings).

SaveSlot comes with three keymaps: its own, and one each in the style of **DataGrip** and **VS Code**. You can change any single shortcut on top of the one you choose.

For themes and the colours of SQL, see [Themes](settings.md#themes) and [SQL colours](settings.md#sql-colours).

## Choose a keymap

1. Open **Settings → Keymap**. **F1 → Change shortcuts…** leads there too.
2. Pick **SaveSlot**, **DataGrip** or **VS Code**. The list shows its shortcuts at once.
3. Click **Save**. The shortcuts work from then on, without a restart.

Shortcuts you changed yourself stay when you pick another keymap.

## Change a shortcut

Click a command in the list, or choose it with the arrow keys and press Enter. A box shows its shortcuts.

- **Add shortcut** waits for the keys. A shortcut has one step (Ctrl+D) or two (Ctrl+K Ctrl+S). SaveSlot takes it when you press a second step, or a second after the first. While it waits, every key is recorded, Escape and Enter included.
- Then Enter accepts the shortcut and Escape cancels it.
- The **×** beside a shortcut removes it.
- The **↶** in the list puts one command back to what the keymap says. **Reset all** does so for every command.

Nothing changes until you click **Save**.

If the keys are taken, the box says by what:

- **In the same area**, take the keys from the other command or choose others. One key cannot do two things in one place.
- **In an area further in**, you can keep both. The inner one wins while you are there. You can also remove it there.
- **In an area further out**, your command takes the keys while you are here. The list then says so next to the other command.
- If a shortcut is also the first step of a longer one, it waits a moment before it runs.

After the first step of a shortcut with two, a key that completes none does nothing. The second step may take five seconds.

SaveSlot asks before you remove the last shortcut of Undo, Redo, Cut, Copy, Paste or Select all.

A letter, digit, sign or Space without Ctrl, Cmd or Alt types text, so it cannot be a shortcut where you type. In text fields, Enter, Escape, Tab, Backspace, Delete, the arrows, Home, End, Page Up and Page Down always do the same. The list shows them as *Fixed*.

Shift and a sign key count as the sign they type: Ctrl+Shift+/ is shown as Ctrl+?. On keyboards with other signs, press the shortcut to see how it is written.

Some keys never reach SaveSlot because your system uses them, such as Cmd+Tab and Cmd+Space on macOS or Alt+F4 on Windows and Linux.

## Find a shortcut

- **Search** finds commands by name, such as `format`, or by keys, such as `ctrl+k`.
- **Find by pressing keys** waits for a shortcut and lists what it runs, the innermost area first. **Search by name** goes back.
- **Changed only** lists the shortcuts you changed.

## Areas

Each shortcut works in an area. The innermost area wins: in the SQL editor, a shortcut of the SQL editor comes before one of the main window, and that comes before one that works everywhere.

## The file `keymap.toml`

Your changes are in `keymap.toml` in the config folder (**Settings → Advanced** opens it). You can edit it by hand. It holds only what differs from the keymap you chose:

```toml
version = 1
preset = "datagrip"          # saveslot, datagrip or vscode

[sql-editor]
RunStatement = ["secondary-enter", "f9"]
DuplicateLine = []           # no shortcut

[macos.main-window]          # only on macOS; also windows and linux
NavigateBack = ["ctrl-["]
```

- A line lists **all** shortcuts of a command and takes the place of the ones in the keymap.
- `secondary` is Cmd on macOS and Ctrl elsewhere, so the file works on both. The other modifiers are `ctrl`, `alt`, `shift` and `cmd`. Two steps are separated by a space: `"secondary-k secondary-s"`. `"shift shift"` is Shift twice.
- The areas are `everywhere`, `connections`, `main-window`, `explorer`, `sql-editor`, `data-grid`, `cell-editor`, `filter-bar`, `find-bar`, `comparison`, `problems`, `recording`, `search` and `text`.
- SaveSlot reads the file when it starts and when you open Settings. Saving in Settings keeps your comments and what you added by hand.
- An unknown command, area or key has no effect. It stays in the file, and **Settings → Keymap** lists it with the reason.
- If two lines give the same shortcut to two commands in one area, the first one has it. Both are marked as a *conflict*. Click one of them to settle it.
- If the file cannot be read at all, SaveSlot tells you and keeps it under another name. When that happens as you open Settings, the shortcuts in use stay, and **Save** writes them to a new file.

Shortcuts from the `[keybindings]` section of `settings.toml` (SaveSlot 0.9 and older) move to this file by themselves. Each then works only in the area of its command.

## What DataGrip and VS Code have and SaveSlot does not

These have no command in SaveSlot, so their keys do nothing: delete line, move a single line, select the next occurrence, and next and previous tab.

- In the DataGrip keymap, **Ctrl+Y** does nothing on Windows and Linux, because it deletes a line in DataGrip. Redo is Ctrl+Shift+Z.
- In the DataGrip keymap on macOS, **Review and apply** stays Cmd+S.

**Review and apply** opens the review in every keymap. No shortcut writes to a database without it.

## External tools

Run a program of your own, such as a formatter, on the file, the selection or the data source in front of you.

### Set one up

1. Open **Settings → External tools** and click **+**.
2. Give it a name and a program. The program is a full path, or a name that SaveSlot looks for in `PATH` and the usual folders. **Choose…** picks a file.
3. Type the arguments, **one per line**. A line is one argument with all its spaces, so you need no quotes.
4. Choose where the output goes: **Background Tasks** shows each line as it comes. **New console** opens a console with the text when the program is done. Nothing in it runs.
5. Click **Save**.

An example for [pgFormatter](https://github.com/darold/pgFormatter), which shows the formatted file in a new console:

| Field | Value |
|---|---|
| Name | `Format with pgFormatter` |
| Program | `pg_format` |
| Arguments | `--keyword-case`<br>`2`<br>`$FILE` |
| Output | New console |

**Working folder** may stay empty. The program then starts in the folder of the file in front, else in the workspace, else in your home folder.

### Placeholders

| Placeholder | Becomes |
|---|---|
| `$FILE` | the full path of the file in front |
| `$FILE_DIR` | its folder |
| `$SELECTION` | the selected text, as one argument |
| `$DATASOURCE_HOST` | the server |
| `$DATASOURCE_PORT` | its port |
| `$DATASOURCE_DB` | the database of the tab; for SQLite the path of the file |
| `$DATASOURCE_USER` | the user |

- A tool never gets the password from SaveSlot. Let it ask, or let it read its own password file. It does see the environment variables SaveSlot was started with, so a password you keep in one is there for it too.
- A server, user or database whose name starts with `-`, and a database with `=` or `://` in it, is not passed on: the program could read it as an option.
- If a placeholder has no value, for example because nothing is selected, the program does not start and SaveSlot says why.
- `${FILE}_old` is for text right behind a placeholder. `$$` is a dollar sign.
- With a proxy, the server and port are the server's own. The tool does not use the proxy.

### Run one

Find it by name in **Search everywhere**, or run **Run external tool…** from Find Action. You can give that action a shortcut.

- If the tool reads the file and it has unsaved changes, SaveSlot offers **Save and run**.
- **Cancel** in Background Tasks ends the program. If that program started others, those may go on, but SaveSlot no longer shows what they print.
- If the program fails, Background Tasks says so. A notice says it too when you have closed that window.
- If the program changes the file, SaveSlot shows the new text.
- There is no shell, so `|`, `>` and `*` are only text. Put them in a script and run that.
- A new console takes up to 8 MiB.

### The file `tools.toml`

The tools are in the config folder:

```toml
version = 1

[[tool]]
name = "Format with pgFormatter"
program = "pg_format"
arguments = ["--keyword-case", "2", "$FILE"]
output = "console"           # or "tasks"
```

`folder` is the working folder. An entry that cannot be used stays in the file, and the settings page says what is wrong with it. SaveSlot does not save an argument that looks like a password. A shared workspace cannot add tools.

## Export and import settings

Take your setup to another computer in one file, or give a colleague one to start from.

### Export

**Settings → Advanced → Export settings…** lists what goes into the file, with a tick for each part: settings, keyboard shortcuts, code style, inspections, live templates, extractors, themes, external tools and data sources. A part in which you have nothing of your own is named below the list.

Passwords are never in the file. If SaveSlot finds something that looks like one, for example in a startup script or in the address of your map server, it writes nothing and says where it is. Remove it, or take the tick from that part.

The file does name your servers, users and folders, so mind who gets it.

Not in the file: query history, consoles, scratches, bookmarks, run configurations, the data sources of a workspace, and the folders of the PostgreSQL and MySQL programs.

### Import

**Settings → Advanced → Import settings…** shows what each part would add and change. Nothing changes until you click **Import**.

- An import adds and updates. It never deletes anything of yours, so limits that would shorten your history are left out.
- **Look at these first** lists what starts programs, runs SQL, reads passwords from elsewhere, sends the places you look at to another map server or allows more than now. Tick only what you know. Quotes, line breaks and invisible characters are written out there, such as `\n` or `\u{202e}`, so nothing can hide. A connection without its tick still comes in, asks for its password and has no script.
- A connection you already have (same server, database and user) gets the new name, folder, colour, time limits and shown schemas. Its password, TLS, read-only and production tag stay. Its folder and colour stay too if your rules for risky statements ask for more there.
- Every other connection is new and asks for its password when you connect. If it goes through a proxy, the preview says which one.
- Themes, shortcuts and settings apply at once. An open connection changes when you connect again.
- Shortcuts for other operating systems are left out and named.

To undo an import, close SaveSlot and copy the files back from `before-import/` in the config folder. It keeps the files from before each of the last five imports. A file that an import added is not in there; delete that one by hand.

A file from a newer SaveSlot cannot be imported. SaveSlot says which version it needs, and you can choose another file.

## All shortcuts

*Ctrl/Cmd* is Cmd on macOS and Ctrl on Windows and Linux. *Same* means as in the SaveSlot keymap.

<!-- shortcuts -->

### Everywhere

| | SaveSlot | DataGrip | VS Code |
|---|---|---|---|
| Quit SaveSlot | Ctrl/Cmd+Q | same | same |
| Switch light / dark theme | Ctrl/Cmd+Alt+T | same | same |
| Show keyboard shortcuts | F1 or Ctrl/Cmd+/ | F1, macOS none | Ctrl/Cmd+K Ctrl/Cmd+S |
| Open settings | Ctrl/Cmd+, | Ctrl+Alt+S, macOS Cmd+, | same |

### Connections

| | SaveSlot | DataGrip | VS Code |
|---|---|---|---|
| New connection | Ctrl/Cmd+N | same | same |
| Connect | Enter | same | same |
| Edit connection | Ctrl/Cmd+E | same | same |
| Duplicate connection | Ctrl/Cmd+D | same | same |
| Copy connection string | Ctrl/Cmd+Shift+C | same | same |
| Delete connection | Delete | same | same |
| Cancel connecting | Esc | same | same |
| Previous connection | Up | same | same |
| Next connection | Down | same | same |

### Main window

| | SaveSlot | DataGrip | VS Code |
|---|---|---|---|
| Show the Files window | Alt+1 | same | Ctrl/Cmd+Shift+E |
| Disconnect | Ctrl/Cmd+Shift+W | none, macOS Cmd+Shift+W | same |
| Reconnect | Ctrl/Cmd+R | none | same |
| Filter the schema tree | Ctrl/Cmd+F | same | same |
| Refresh | F5 | Ctrl+F5, macOS F5 | same |
| Close tab | Ctrl/Cmd+W | Ctrl+F4, macOS Cmd+W | Ctrl+F4 or Ctrl+W, macOS Cmd+W, Linux Ctrl+W |
| Move tab left | Ctrl/Cmd+Shift+PageUp | same | same |
| Move tab right | Ctrl/Cmd+Shift+PageDown | same | same |
| New query console | Ctrl/Cmd+T | same | Ctrl/Cmd+N |
| Go to object | Ctrl/Cmd+N | Ctrl+N, macOS Cmd+O | Ctrl/Cmd+Shift+O |
| Show bookmarks | Shift+F11 | Shift+F11, macOS Cmd+F3 | same |
| Go to file | Ctrl/Cmd+Shift+N | Ctrl+Shift+N, macOS Cmd+Shift+O | same |
| Go to symbol in the workspace's files | Ctrl/Cmd+Alt+Shift+N | Ctrl+Alt+Shift+N, macOS Cmd+Alt+O | Ctrl/Cmd+T |
| Find action | Ctrl/Cmd+Shift+A | same | Ctrl/Cmd+Shift+P or F1 |
| Search everywhere | Ctrl/Cmd+K or Shift Shift | Shift Shift | Ctrl/Cmd+P |
| Search in view, routine and trigger sources | Ctrl/Cmd+Shift+F | same | same |
| Back | Ctrl+Alt+Left, macOS Cmd+[ | same | Alt+Left, macOS Ctrl+-, Linux Ctrl+Alt+- |
| Forward | Ctrl+Alt+Right, macOS Cmd+] | same | Alt+Right, macOS Ctrl+_, Linux Ctrl+_ |

### Schema tree

| | SaveSlot | DataGrip | VS Code |
|---|---|---|---|
| Bookmark the object | F11 | F11, macOS F3 | same |
| Previous item | Up | same | same |
| Next item | Down | same | same |
| Collapse / go to parent | Left | same | same |
| Expand | Right | same | same |
| Open the selected item | Enter | same | same |
| Quick documentation | Ctrl+Q | Ctrl+Q, macOS F1 | Ctrl/Cmd+K Ctrl/Cmd+I |
| Find usages and rename | Alt+F7 | same | Shift+F12 |
| Generate SQL | none | Alt+Insert, macOS Cmd+N | same |
| Modify the object | none | Ctrl+F6, macOS none | same |

### SQL editor

| | SaveSlot | DataGrip | VS Code |
|---|---|---|---|
| Save the file | Ctrl/Cmd+S | same | same |
| Save as a new file | Ctrl/Cmd+Alt+S | none, macOS Cmd+Alt+S | Ctrl/Cmd+Shift+S |
| Add or remove a bookmark | F11 | F11, macOS F3 | same |
| Bookmark with a digit or letter | Ctrl/Cmd+F11 | Ctrl+F11, macOS Alt+F3 | same |
| Quick documentation for the name | Ctrl+Q | Ctrl+Q, macOS F1 | Ctrl/Cmd+K Ctrl/Cmd+I |
| Run the statement under the cursor | Ctrl/Cmd+Enter | same | same |
| Run the subquery or WITH query under the cursor on its own | Ctrl/Cmd+Alt+I | same | same |
| Run the whole script | Ctrl/Cmd+Shift+Enter | same | same |
| Run in a transaction and roll it back (dry run) | Ctrl/Cmd+Alt+Shift+Enter | same | same |
| Show the query plan of the statement without running it | Ctrl+Alt+E, macOS Ctrl+Cmd+Alt+E | none, macOS Ctrl+Cmd+Alt+E | same |
| Run the statement and show the plan with real timings (writes are rolled back) | Ctrl+Alt+Shift+E, macOS Ctrl+Cmd+Alt+Shift+E | same | same |
| Format the selection, or the whole script | Ctrl/Cmd+Alt+L | same | Alt+Shift+F, Linux Ctrl+Shift+I |
| Extend the selection to the enclosing clause or statement | Alt+Up | Ctrl+W, macOS Alt+Up | Alt+Shift+Right, macOS Ctrl+Cmd+Shift+Right |
| Shrink the selection again | Alt+Down | Ctrl+Shift+W, macOS Alt+Down | Alt+Shift+Left, macOS Ctrl+Cmd+Shift+Left |
| Comment or uncomment the lines | Ctrl/Cmd+Alt+/ | Ctrl/Cmd+/ | Ctrl/Cmd+/ |
| Wrap the selection in a block comment, or unwrap it | Ctrl/Cmd+? | Ctrl+?, macOS Cmd+Alt+/ | Alt+Shift+A, Linux Ctrl+Shift+A |
| Duplicate the line or selection | Ctrl/Cmd+D | same | Alt+Shift+Down, Linux Ctrl+Alt+Shift+Down |
| Move the statement up | Ctrl/Cmd+Alt+Shift+Up | Ctrl/Cmd+Shift+Up | Alt+Up |
| Move the statement down | Ctrl/Cmd+Alt+Shift+Down | Ctrl/Cmd+Shift+Down | Alt+Down |
| Join lines | Ctrl/Cmd+Shift+J | Ctrl+Shift+J | same |
| Toggle upper and lower case of the selection | Ctrl/Cmd+Shift+U | same | same |
| Upper-case the selection or word | Ctrl/Cmd+Alt+Shift+U | same | same |
| Lower-case the selection or word | Ctrl/Cmd+Alt+Shift+L | same | same |
| Go to the declaration of the name | Ctrl/Cmd+B | same | F12 |
| Fold all statements and subqueries | Ctrl/Cmd+Alt+{ | same | Ctrl/Cmd+K Ctrl/Cmd+0 |
| Unfold everything | Ctrl/Cmd+Alt+} | same | Ctrl/Cmd+K Ctrl/Cmd+J |
| Show completions | Ctrl/Cmd+Space | Ctrl+Space | Ctrl+Space |
| Cancel the running query | Esc | same | same |
| Show quick fixes and code actions | Alt+Enter or Ctrl/Cmd+. | same | Ctrl/Cmd+. |
| Commit the open transaction | Ctrl/Cmd+Alt+Enter | same | same |
| Show or hide the query history | Ctrl+Alt+H, macOS Cmd+H | Ctrl+Alt+E, macOS Cmd+H | same |

### Data grid

| | SaveSlot | DataGrip | VS Code |
|---|---|---|---|
| Go to the row a foreign-key cell references | Ctrl/Cmd+B | same | same |
| Copy selection | Ctrl/Cmd+C | same | same |
| Copy selection with headers | Ctrl/Cmd+Shift+C | same | same |
| Extend selection up | Shift+Up | same | same |
| Extend selection down | Shift+Down | same | same |
| Extend selection left | Shift+Left | same | same |
| Extend selection right | Shift+Right | same | same |
| Edit the cell | Enter or F2 | same | same |
| Edit the cell in the value editor | Shift+Enter | same | same |
| Set the cell to NULL | Ctrl/Cmd+Shift+N | same | same |
| Delete the row | Ctrl/Cmd+Delete | same | same |
| Insert a row | Ctrl/Cmd+Insert | same | same |
| Fill down: copy the top row of the selection into the rows below | Ctrl/Cmd+D | same | same |
| Paste into the selected cells | Ctrl/Cmd+V | same | same |
| Paste as new rows | Ctrl/Cmd+Shift+V | same | same |
| Find in the loaded rows | Ctrl/Cmd+F | same | same |
| Next match | F3 | F3, macOS Cmd+G | same |
| Previous match | Shift+F3 | Shift+F3, macOS Cmd+Shift+G | same |
| Review and apply changes | Ctrl/Cmd+S | Ctrl+Enter, macOS Cmd+S | same |
| Cycle a boolean: true, false, NULL | Space | same | same |
| Export the table | Ctrl/Cmd+Shift+E | same | same |

### While editing a cell

| | SaveSlot | DataGrip | VS Code |
|---|---|---|---|
| Cancel the edit | Esc | same | same |
| Commit and edit the next cell | Tab | same | same |
| Commit and edit the previous cell | Shift+Tab | same | same |

### Filter bar

| | SaveSlot | DataGrip | VS Code |
|---|---|---|---|
| Revert to the applied filter | Esc | same | same |

### Find bar

| | SaveSlot | DataGrip | VS Code |
|---|---|---|---|
| Previous match | Shift+Enter | same | same |
| Close the find bar | Esc | same | same |

### Comparison

| | SaveSlot | DataGrip | VS Code |
|---|---|---|---|
| Next difference | F7 | same | same |
| Previous difference | Shift+F7 | same | same |

### Problems of a DDL folder

| | SaveSlot | DataGrip | VS Code |
|---|---|---|---|
| Previous problem | Up | same | same |
| Next problem | Down | same | same |
| Open the file of the problem | Enter | same | same |

### Recording

| | SaveSlot | DataGrip | VS Code |
|---|---|---|---|
| Step back | Shift+F7 | same | same |
| Step over | F8 | same | same |
| Step into | F7 | same | same |
| Step out | Shift+F8 | same | same |
| Go to the next breakpoint | F9 | same | same |
| Go to the previous breakpoint | Shift+F9 | same | same |
| Set or remove a breakpoint | Ctrl/Cmd+F8 | same | same |
| Copy selected cells of the result | Ctrl/Cmd+C | same | same |

### Search

| | SaveSlot | DataGrip | VS Code |
|---|---|---|---|
| Previous result | Up | same | same |
| Next result | Down | same | same |
| Next tab | Tab | same | same |
| Previous tab | Shift+Tab | same | same |

### Typing in any text field

| | SaveSlot | DataGrip | VS Code |
|---|---|---|---|
| Undo | Ctrl/Cmd+Z | same | same |
| Redo | Ctrl+Y, macOS Cmd+Shift+Z | Ctrl/Cmd+Shift+Z | same |
| Cut | Ctrl/Cmd+X | same | same |
| Copy | Ctrl/Cmd+C | same | same |
| Paste | Ctrl/Cmd+V | same | same |
| Select all | Ctrl/Cmd+A | same | same |
| Find | Ctrl/Cmd+F | same | same |
| Replace | Ctrl+H, macOS Cmd+Alt+F | Ctrl/Cmd+R | same |
| Indent | Ctrl+], macOS none | same | Ctrl/Cmd+] |
| Outdent | Ctrl+[, macOS none | same | Ctrl/Cmd+[ |
| Add a cursor above | Ctrl/Cmd+Alt+Up, Linux Alt+Shift+Up | same | same |
| Add a cursor below | Ctrl/Cmd+Alt+Down, Linux Alt+Shift+Down | same | same |
| Delete to the start of the line | none, macOS Cmd+Backspace | same | same |
| Delete to the end of the line | none, macOS Cmd+Delete | same | same |
| Delete the word before | Ctrl+Backspace, macOS Alt+Backspace | same | same |
| Delete the word after | Ctrl+Delete, macOS Alt+Delete | same | same |
| Go to the start of the line | none, macOS Cmd+Left or Ctrl+A | same | same |
| Go to the end of the line | none, macOS Cmd+Right or Ctrl+E | same | same |
| Go to the start of the text | Ctrl+Home, macOS Cmd+Up | same | same |
| Go to the end of the text | Ctrl+End, macOS Cmd+Down | same | same |
| Go to the word before | Ctrl+Left, macOS Alt+Left | same | same |
| Go to the word after | Ctrl+Right, macOS Alt+Right | same | same |
| Select to the start of the line | none, macOS Cmd+Shift+Left or Ctrl+Shift+A | same | same |
| Select to the end of the line | none, macOS Cmd+Shift+Right or Ctrl+Shift+E | same | same |
| Select to the start of the text | Ctrl+Shift+Home, macOS Cmd+Shift+Up | Ctrl+Shift+Home, macOS none | same |
| Select to the end of the text | Ctrl+Shift+End, macOS Cmd+Shift+Down | Ctrl+Shift+End, macOS none | same |
| Select to the word before | Ctrl+Shift+Left, macOS Alt+Shift+Left, Linux Ctrl+Shift+Left or Alt+Shift+Left | same | Ctrl+Shift+Left, macOS Alt+Shift+Left |
| Select to the word after | Ctrl+Shift+Right, macOS Alt+Shift+Right, Linux Ctrl+Shift+Right or Alt+Shift+Right | same | Ctrl+Shift+Right, macOS Alt+Shift+Right |

<!-- end of shortcuts -->
