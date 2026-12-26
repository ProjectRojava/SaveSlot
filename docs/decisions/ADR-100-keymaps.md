# ADR-100: One table of shortcuts, made from a preset and the user's changes

- **Status:** Accepted (v0.10). Replaces the shortcut table and the `[keybindings]` section of ADR-011.

## Context

v0.10 brings keymaps in the style of DataGrip and VS Code, and shortcuts the user can change. Until now the defaults were registered with GPUI, then the user's own were added on top without an area. Such a shortcut won everywhere: Cmd+Z for a command took Undo away while typing. The UI library also registers about 80 shortcuts for text fields, which no check of ours saw. On macOS, for example, Cmd+[ indented instead of going back.

## Decision

1. **One computed table.** `saveslot-core::keymap` builds it from the SaveSlot preset, the chosen preset and the user's file, for each command in each of its areas. A user's entry comes first, then the preset, then SaveSlot, and a key goes to one command per area. `keymap::install` clears all shortcuts of the app and registers the table. F1, Find action, tooltips, hints and the Keymap page read the same table.
2. **The innermost area wins**, which is GPUI's own rule for key contexts. *Everywhere* is bound to `Root`, the outermost context, because GPUI ranks a shortcut without a context highest. A test compares the table with GPUI for every key, preset and nesting of areas.
3. **Text fields are an area.** The library's shortcuts for them that the table covers are left out when it is registered, and the table's are bound to `Input`. Enter, Escape, Tab, Backspace, Delete, the arrows and the page keys stay the library's, and an area that is always a text field accepts only those that the field hands on to it. A test fails when an update of the library brings a text shortcut we do not know.
4. **`keymap.toml` holds only what differs** from the preset, with an area per section and optional sections per system. `secondary` is Cmd on macOS and Ctrl elsewhere. What cannot be used is skipped, kept and listed with the reason. The presets have the same form. The file follows ADR-096 (`version`, `needs`).
5. **A save writes only the changes of the page onto the file as it is then**, so an edit made by hand meanwhile stays.
6. **`settings.toml` stays at version 2.** SaveSlot 0.9 reads it without `[keybindings]`; a new number would make 0.9 set all settings aside. The section moves once: `keymap.toml` is written first and the section removed after it.
7. **Command names are frozen from v0.10 on**, as are the area names. A renamed command keeps its old name in `ALIASES`.
8. **Shortcuts go through the same checks as clicks.** *Review and apply* opens the review in every preset.

## What was found on the way

- **macOS menus.** GPUI gives the window a key before the menu bar sees it, and a key the window has handled never reaches the menu. The recorder of the Keymap page handles every key, so the menus stay in place while it listens. The keys shown in the menus are read when the menus are set, so they are set again after each change of the keymap.
- **Without a focus no shortcut works**, because then there is no context, not even `Root`. The app takes the focus back half a second after it is lost.
- **Shift twice** is a shortcut of two steps. GPUI does not notice the mouse in between, so the main window does.
- **A key that is held down** arrives again and again. The recorder counts it once until it, or a modifier, goes up. macOS does not report a key that goes up while Cmd is down.
- **Shift and a sign.** macOS and Linux report Ctrl+Shift+/ as Ctrl+? without Shift, so a shortcut written with Shift never ran. The sign is the one spelling, in files, in the table and on screen. A file that says `ctrl-shift-/` is read as on a US keyboard.
- **A second step that completes nothing.** GPUI hands it to what has the focus, so Ctrl+K Ctrl+X would cut, and it waits without a limit. SaveSlot swallows such a key and ends the wait after five seconds (`keymap/two_steps.rs`). A first step that is also a shortcut of its own is left to GPUI, which runs it after a second.
- **A dialog keeps the focus.** When the control with the focus goes away inside a dialog, the focus goes to the dialog, never to the window behind it.
- **Enter in Settings** went to the dialog, which closed without saving. It now presses the button that has the focus.

## Rejected

- **Layers in GPUI** (defaults, preset and changes registered one after another). Moving a shortcut needs an entry that switches the old one off, and the page would still have to work out what won.
- **A full copy in the user's file.** Shortcuts added in later versions would never reach the user.

## Consequences

- A new action needs a row in the catalogue, or a test fails. Two areas that share a key on purpose need a pair in `MEANT`.
- The presets follow the public documentation and source of DataGrip and VS Code. Cmd+Enter for *Review and apply* on macOS could not be confirmed and is left out.
- A shortcut means the character it types on the keyboard layout in use. Shortcuts such as Ctrl+[ are hard to reach on some layouts.
