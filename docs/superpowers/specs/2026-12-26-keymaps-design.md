# Keymaps

Phase 17i (CU-2). Size: a project. It touches how every shortcut is registered, the settings window,
the shortcut list, Find Action and one new file.

Decisions marked **(owner)** were made by the owner. The rest are our calls, open to correction.

## Intent

People coming from DataGrip or VS Code should be able to work on the first day with the shortcuts they
know, and anyone should be able to change a shortcut and trust that it does what the screen says.
(Assumption: the phase doc gives the goal; the second half is our reading of "conflicts found and
resolved rather than silently shadowing each other".)

## What is wrong today

Seen in a throwaway test in the SQL editor on macOS, or read in the code where marked.

- A custom shortcut from `settings.toml` belongs to no area and wins in all of them: binding Cmd+Z
  takes Undo away while typing, and nothing says so.
- The text editor has about 80 shortcuts of its own, from the UI library. Our conflict test does not see
  them. On macOS, Cmd+[ and Cmd+] indent instead of going back and forward, and Cmd+Shift+F opens
  Replace instead of Search sources.
- On Windows and Linux, Ctrl+H opens Replace instead of the query history (read in the code).
- Ctrl/Cmd+Shift+N picks a developer's test notification before **Go to file**.
- Some texts name a shortcut directly ("Filter objects (Ctrl+F)"), so they would be wrong after a change.

## Goals

- Three presets: SaveSlot, DataGrip, VS Code.
- The user's own changes on top, in `keymap.toml`. They stay when the preset changes.
- The text editor's own shortcuts are part of it **(owner)**.
- A Keymap page in Settings: find by name or by pressing keys, change, remove, reset, settle conflicts.
- What the app shows (F1, Find Action, tooltips, menus, hints) is always what the keys do.
- Action names that stay valid from v0.10 on.

## Non-goals

- New commands. DataGrip and VS Code have some that SaveSlot lacks: delete line, move line, select the
  next occurrence, next and previous tab. Their keys do nothing, and the user docs list them.
- More presets, sharing presets as files, or importing a keymap from another tool.
- Mouse shortcuts, and keys held while another is pressed (DataGrip's "Ctrl twice, then Up").
- Shortcuts for actions that need something passed to them, such as copying with a named template.
- A question at first start about which tool the user comes from. It would help people find this, and
  can be added later without changing any file.

What would make this a failure even if it works: a shortcut that is shown and does something else, or a
changed shortcut that takes away a basic key such as Undo without a word.

## Approaches

1. **One computed table** (chosen by the owner). Preset, the user's changes and the editor's keys are
   combined into one final table, which replaces every shortcut in the running app. All views and the
   conflict check read that table. The cost: SaveSlot works out itself which shortcut wins, so tests
   must hold that against GPUI's real behaviour.
2. **Layers left to GPUI.** Defaults, preset and changes are added one after another. Less to build at
   first, but moving a shortcut needs an entry that switches the old one off, and the conflict page still
   has to work out what won.
3. **A full copy in the user's file.** Simplest, but shortcuts added or corrected in later versions never
   reach the user.

## Areas

A shortcut belongs to an area: the place where it works. These names are used in the files and are frozen.

| In the file | Shown as | Inside |
|---|---|---|
| `everywhere` | Everywhere | |
| `connections` | Connections | everywhere |
| `main-window` | Main window | everywhere |
| `explorer` | Schema tree | main window |
| `sql-editor` | SQL editor | main window |
| `data-grid` | Data grid | main window, SQL editor (results) |
| `cell-editor`, `filter-bar`, `find-bar` | While editing a cell, Filter bar, Find bar | data grid |
| `comparison`, `problems` | Comparison, Problems of a DDL folder | main window |
| `search` | Search | everywhere |
| `text` | Typing in any text field | all of the above |

**One rule: the innermost area wins.** `everywhere` is the weakest, unlike today, where it beats all others.
If the inner command does not apply at that moment, the key goes on to the next area, as it does today.

A key that types a character (a letter, digit, sign or Space without Ctrl, Cmd or Alt) never fires while
the cursor is in a text field, and cannot be assigned in `sql-editor` or `text`. This replaces today's
special grid area for Space.

## The table

For each command in each area: the user's entry if there is one, else the preset's, else the SaveSlot
preset's, unless the chosen preset uses that key in the same area for something else. Then the command
has no shortcut, and the page says which command has the key.

An entry lists **all** keys of a command and replaces the preset's list. An empty list means no shortcut.
If two entries of the user's file claim the same key in one area, the first in the file wins and both are
shown as a conflict.

### Text fields

Undo, Redo, Cut, Copy, Paste, Select all, Find, Replace, Indent, Outdent, Add cursor above and below, and
the commands that move, select or delete by word, line or document can be changed. They get SaveSlot names,
so an update of the UI library cannot break a file.

Enter, Escape, Tab, Backspace, Delete, the arrows, Home, End, Page Up and Page Down stay fixed in text
fields. The page shows them as "Fixed". Shortcuts of the library's lists, menus and dialogs are fixed too.

### Changes to the SaveSlot preset

It stays as it is today, except where a shortcut does not do what our docs say:

| Command | Today | New |
|---|---|---|
| Test notification | Ctrl/Cmd+Shift+N | none, so **Go to file** works |
| Replace (macOS) | Cmd+Shift+F | Cmd+Alt+F, so **Search sources** works |
| Indent, Outdent (macOS) | Cmd+], Cmd+[, Tab, Shift+Tab | Tab, Shift+Tab, so **Forward** and **Back** work |
| Query history (Windows, Linux) | Ctrl+H, which opens Replace | Ctrl+Alt+H |

Pressing Shift twice for Search everywhere is handled apart from the table today. It moves into the table
as `"shift shift"`, so it can be changed too.

## The presets

Only differences from the SaveSlot preset are listed. "—" means no shortcut because the key is taken.
Sources: the default keymap pages of DataGrip 2026.3 and VS Code, read on 2026-12-26. Rows marked * are
not on those pages; the builder checks them in the program itself before shipping, or drops them.
Checked on 2026-12-26 in the public source of IntelliJ and VS Code: Go to object, and both Close tab rows.
Dropped: Cmd+Enter for Review and apply on macOS, which only DataGrip's own code could confirm. It stays Cmd+S.

### DataGrip

| Command | Windows, Linux | macOS |
|---|---|---|
| Search everywhere | Shift twice | Shift twice |
| Open settings | Ctrl+Alt+S | same |
| Save as | — | same |
| Go to object * | same (Ctrl+N) | Cmd+O |
| Go to file | same | Cmd+Shift+O |
| Go to symbol | same | Cmd+Alt+O |
| Extend, shrink selection | Ctrl+W, Ctrl+Shift+W | same |
| Close tab * | Ctrl+F4 | same |
| Disconnect | — | same |
| Move statement up, down | Ctrl+Shift+Up, Down | Cmd+Shift+Up, Down |
| Line comment | Ctrl+/ | Cmd+/ |
| Block comment | same | Cmd+Alt+/ |
| Keyboard shortcuts | F1 | — |
| Quick documentation | same | F1 |
| Join lines | same | Ctrl+Shift+J |
| Completion | same | Ctrl+Space |
| Replace | Ctrl+R | Cmd+R |
| Reconnect | — | — |
| Redo | Ctrl+Shift+Z only | same |
| Find next, previous (grid) | same | Cmd+G, Cmd+Shift+G |
| Bookmark, with mnemonic, list | same | F3, Alt+F3, Cmd+F3 |
| Review and apply (grid) | Ctrl+Enter | same |
| Refresh | Ctrl+F5 | same |
| Query history | Ctrl+Alt+E | same |
| Explain | — | same |
| Modify object | Ctrl+F6 | same |
| Generate SQL | Alt+Insert | Cmd+N |
| Select to start, end of text | same | — |

On Windows and Linux, Ctrl+Y does nothing: in DataGrip it deletes a line, which SaveSlot cannot do, and
Redo would be a surprise there.

### VS Code

| Command | Windows | Linux | macOS |
|---|---|---|---|
| Find action | Ctrl+Shift+P, F1 | same as Windows | Cmd+Shift+P, F1 |
| Search everywhere | Ctrl+P | Ctrl+P | Cmd+P |
| Go to object | Ctrl+Shift+O | Ctrl+Shift+O | Cmd+Shift+O |
| Go to symbol | Ctrl+T | Ctrl+T | Cmd+T |
| New query tab | Ctrl+N | Ctrl+N | Cmd+N |
| Keyboard shortcuts | Ctrl+K Ctrl+S | Ctrl+K Ctrl+S | Cmd+K Cmd+S |
| Close tab | Ctrl+F4, Ctrl+W * | Ctrl+W | same |
| Back, forward | Alt+Left, Right | Ctrl+Alt+-, Ctrl+Shift+- | Ctrl+-, Ctrl+Shift+- |
| Go to declaration | F12 | F12 | F12 |
| Find usages (tree) | Shift+F12 | Shift+F12 | Shift+F12 |
| Quick documentation | Ctrl+K Ctrl+I | Ctrl+K Ctrl+I | Cmd+K Cmd+I |
| Quick fixes | Ctrl+. | Ctrl+. | Cmd+. |
| Completion | same | same | Ctrl+Space |
| Format | Shift+Alt+F | Ctrl+Shift+I | Shift+Alt+F |
| Extend, shrink selection | Shift+Alt+Right, Left | same as Windows | Ctrl+Shift+Cmd+Right, Left |
| Duplicate line | Shift+Alt+Down | Ctrl+Shift+Alt+Down | Shift+Alt+Down |
| Move statement up, down | Alt+Up, Down | Alt+Up, Down | Alt+Up, Down |
| Line comment | Ctrl+/ | Ctrl+/ | Cmd+/ |
| Block comment | Shift+Alt+A | Ctrl+Shift+A | Shift+Alt+A |
| Fold, unfold all | Ctrl+K Ctrl+0, Ctrl+K Ctrl+J | same as Windows | Cmd+K Cmd+0, Cmd+K Cmd+J |
| Indent, Outdent | same | same | Cmd+], Cmd+[ as well as Tab |
| Select by character or word with Shift+Alt+Right, Left | — | — | same |
| Save as | Ctrl+Shift+S | Ctrl+Shift+S | Cmd+Shift+S |
| Files window | Ctrl+Shift+E | Ctrl+Shift+E | Cmd+Shift+E |

Ctrl+D does nothing in the editor: in VS Code it selects the next match, which SaveSlot cannot do.

The last row of the DataGrip table and the selection row of the VS Code table are there because the text
editor would otherwise keep those keys for itself. They hold for every text field, not only the SQL editor.

Computed from today's shortcuts and these tables, for all three systems: no preset has two commands on one
key in one area. Some keys are used by an inner area on purpose; the builder found more than the two
named here, and each pair is listed, with its reason, in `MEANT` in the catalogue. Ctrl/Cmd+F finds in the
editor or grid and filters the tree elsewhere. Ctrl+Q shows documentation in the editor and tree and quits
elsewhere (not on macOS).

A preset may not use a key both alone and as the start of a two-step shortcut, since the first would
have to wait. A test checks this.

**Every shortcut goes through the same checks as a click.** Review and apply opens the review; no preset
can write to a database in one key press that takes more than one today.

## The Keymap page

A page of the Settings window. Like the others, it changes a draft; **Save** applies it at once.

```
Keymap     [ SaveSlot ▾ ]                        3 changed · 1 conflict

[ Search by name…                    ]  [ ⌨ Press keys ]   [ ] Changed only

SQL editor
  Run statement            Ctrl+Enter   F9            changed  ↺
  Extend selection         Ctrl+W
  Save as                  none     Ctrl+Alt+S opens settings in this keymap
Main window
  Back                     Ctrl+Alt+Left
```

- **Change:** choosing a row opens a small box with its keys. **Add shortcut** listens: it takes one or two
  key presses and stops a second after the last one. Enter then accepts and Escape cancels, so everything
  works without a mouse, and Enter and Escape can themselves be recorded.
- While it listens, nothing else reacts, menus included.
- **Same key, same area:** the box says "Ctrl+W is Close tab in the main window" and offers **Take it from
  Close tab** or **Choose other keys**. There is no way to save both.
- **Same key, inner area:** a note, not an error: "While you type, Ctrl+R is Replace". It offers to remove
  it there. The page does not warn about pairs that are meant to be so, such as Enter in the grid and in
  the tree; that reviewed list exists today and stays.
- **Undo, Redo, Cut, Copy, Paste and Select all:** taking the last key of one of these asks first.
- **Reset** works for one command, and for all. Both show in the draft before saving.
- **Press keys** searches: it lists every command the pressed keys run, by area, the winner first.
- Commands that only work from their own menu, because they need what was clicked, are not listed.
- Keys the system takes for itself (Cmd+Tab, Alt+F4) never reach SaveSlot; a shortcut that uses one of the
  known ones gets a note.
- Buttons and lists have names for screen readers, and the state ("changed", "conflict") is text, not
  colour alone.

## `keymap.toml`

In the config folder. Frozen in v0.10 (Phase 18.6).

```toml
version = 1
needs = "0.10.0"
preset = "datagrip"          # saveslot, datagrip or vscode

[sql-editor]
RunStatement = ["secondary-enter", "f9"]
DuplicateLine = []           # no shortcut

[macos.main-window]          # also windows and linux: only there, instead of the above
NavigateBack = ["ctrl-["]
```

- `secondary` is Cmd on macOS and Ctrl elsewhere. The page writes it, so a file works on another system
  (17k moves setups between machines). `ctrl` and `cmd` are read as they are.
- The shipped presets have the same form, so there is one reader.
- The file holds only what differs from the preset. Comments and order are kept on save.
- An unknown command, area or key is skipped, kept in the file and listed on the page with the reason. An
  unknown preset is read as SaveSlot, with a notice.
- A file that cannot be read as TOML is set aside and reported, and one from a newer SaveSlot is left
  alone, as for the other files (ADR-096).
- Changes made by hand apply at the next start or when Settings opens.

### Moving `[keybindings]` out of `settings.toml`

Once, at start: each entry becomes the command's own area plus its present keys and the added one. Then
`keymap.toml` is written, and only after that is the section removed from `settings.toml`, so a crash
between the two repeats the step without harm. An entry that cannot be moved stays out and is named in a
notice.

The phase doc asks for a new `settings.toml` version. We leave it at 2: 0.9 reads a file without that
section correctly, and a new number would make it set all settings aside.

## Action names

Every command that can have a shortcut has one row in a catalogue: name, areas, description. The names are
frozen in v0.10; a later rename keeps the old name as an alias, and reading an alias never fails.

Now is the last cheap moment to rename. Proposed, with the old names as the first aliases:

| Now | New | Why |
|---|---|---|
| `ToggleHistory` | `ToggleQueryHistory` | there are two histories |
| `ShowHistory` | `ShowFileHistory` | |
| `DiffWithHead` | `CompareWithHead` | the app says Compare |
| `MaintenanceDialog` | `RunMaintenance` | a verb, like the others |
| `CockroachJobDialog` | `RunCockroachJob` | |
| `VirtualKeys` | `EditVirtualKeys` | |
| `QuickDocumentation` | `ShowDocumentation` | |
| `QuickFilterColumn` | `FilterColumn` | |
| `SelectStarQuery` | `NewSelectQuery` | |

Find Action builds its titles from the names, so these titles change too.

`ShowTestNotification` and `ForcePanic` are developer tools and not part of the frozen list.

## How it fits together

- **`saveslot-core`** (pure): areas, the reader and writer of the file form, the final table, conflicts,
  the search by keys, the aliases. Nothing here knows GPUI.
- **`saveslot-store`**: `keymap.toml` on disk and the move from `settings.toml`.
- **`saveslot-app`**: the catalogue, the three preset files, registering the table, the page.
- **Registering:** the library's shortcuts are remembered once at start. A change clears all shortcuts and
  adds the remembered ones, without those of text fields that the table replaces, and then the table. Menus
  are set again, since they show the keys.
- F1, Find Action, tooltips and hints read the final table. Texts with a shortcut written into them get it
  from there. F1 marks the ones the user changed.
- The window for files of a newer SaveSlot uses the SaveSlot preset, since it must not read any file.

## Risks

- **Our rule and GPUI's could differ.** A test takes every area with its real nesting, asks GPUI which
  command wins for every key of every preset, and compares.
- **macOS menus take their shortcuts before the window does.** Recording Cmd+Q must not quit. If GPUI does
  not hold them back, the menus are cleared while listening. The builder tries this first.
- **An update of the UI library may add shortcuts.** A test fails on any text field shortcut that is neither
  in the catalogue nor in the list of fixed ones.
- **Keyboard layouts.** Keys mean what they type on the layout in use, as today. Shortcuts such as Ctrl+[
  are hard to reach on some layouts; that is not solved here.

## Done when

- Unit and property: the final table for each preset and system; conflicts in one area, across areas and
  with two-step shortcuts; the file form survives a round trip with comments; bad entries are kept;
  aliases; the move from `[keybindings]`, also when repeated.
- Each preset on each system has no conflict, no key both alone and as a first step, and no command
  without a row in the catalogue.
- The DataGrip preset holds a list of the commands with a DataGrip equivalent, and a test that each has
  that shortcut (parent criterion 6).
- UI: change a key and it works without a restart; take a key from another command; search by pressing;
  switch presets and keep changes; a removed shortcut is gone from F1, Find Action and tooltips; Go to file,
  Back, Forward, Search sources and Query history work from inside the editor.
- By hand, in a real window: recording on macOS with the menu bar, Shift twice, two-step shortcuts.
- ADR-100 (one table, the innermost area wins, the file form, frozen names), `docs/user/customization.md`
  (new: keymaps, with the full tables and what has no equivalent), `docs/user/settings.md`,
  `docs/user/query-history.md`, `docs/user/sql-editor.md`, `CONTEXT.md` (**Keymap**, **Area**) and
  `CHANGELOG.md` are updated.

## Left to the builder

Names of types, how listening is done, how a row is edited in detail, which unlisted commands need what was
clicked, and wording beyond what is quoted here.
