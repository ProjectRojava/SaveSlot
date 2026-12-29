# Themes

Phase 17j (CU-3). Size: a project, a small one. It touches the theme code, the settings file, two
pages of Settings and the start-up of the main window.

Decisions marked **(owner)** were made by the owner. The rest are our calls, open to correction.

## Intent

People who find today's themes hard to read get one made for reading. People who make a theme of their
own see it change as they save it. (Assumption: the phase doc gives the features, not the reasons.)

## What is wrong today

- No built-in theme aims at high contrast. The default ones have text at 4.5:1 and up.
- Theme files are read at start and when Settings opens. If a file is broken at that moment, its theme is
  gone and the default is used.
- **System** looks at the operating system only at start, and not even then if the user has ever switched
  with Ctrl/Cmd+Alt+T: the remembered switch wins from then on.
- The colours of SQL can only be changed by writing a whole theme.
- A theme file without editor colours leaves those of the theme before it in place.

## Goals

- Two high-contrast themes, light and dark.
- A saved theme file shows at once. A broken one is named, and its last good version stays.
- **System** follows the operating system at start and while running.
- Own colours for the parts of SQL, on top of any theme.

## Non-goals

- Named colour schemes to share or switch between; editing a theme inside SaveSlot.
- Bold or italic per part, background colours, colours with transparency.
- Turning high contrast on by itself: GPUI does not report the system's setting for it.
- Following the system in the window about files of a newer SaveSlot, which stays open for a moment only.

What would make this a failure even if it works: a high-contrast theme with some text that is hard to
read, or an app that jumps back to the default look while someone is halfway through editing a theme.

## Approaches to own colours

1. **On top of any theme** (chosen by the owner). Settings hold only what the user changed. Small, and the
   colours stay when the theme changes.
2. **Named colour schemes, as in DataGrip.** More powerful, but a second theme system to keep.
3. **Theme files only.** Nothing to build, but one changed colour needs a copy of a whole theme.

## High-contrast themes

`SaveSlot High Contrast Light` and `SaveSlot High Contrast Dark`, listed after the Pixel themes. They have
the regular fonts, icons and 4 px corners, not the pixel look. The look is as in the mock-up **(owner)**:

| | Dark | Light |
|---|---|---|
| Background, panels and bars | `#000000`, `#101010` | `#ffffff`, `#f5f5f5` |
| Raised, hovered, pressed | `#242424`, `#303030`, `#303030` | `#e6e6e6`, `#dcdcdc`, `#dcdcdc` |
| Border | `#949494` | `#595959` |
| Text, quieter text | `#ffffff`, `#d4d4d4` | `#000000`, `#363636` |
| Accent (also blue), text on it and on status colours | `#8cc8ff`, `#000000` | `#0a3a9c`, `#ffffff` |
| Keywords (also magenta) | `#ffa3e4` | `#7a0068` |
| Green, orange | `#8ff08f`, `#ffb87a` | `#0a4a18`, `#6b2a00` |
| Yellow, red, cyan | `#ffe066`, `#ffa8a8`, `#7ff0ea` | `#4d3a00`, `#850010`, `#00454b` |

**The rule:** text is at least 7:1 against everything it can sit on; borders and icons at least 3:1.
Some things built for the other themes would break it and differ here:

- **Selected text and rows.** Their tint is a part of the accent colour. At today's strength SQL colours fall
  to 5.3:1. Here the tint is weaker, 18 % in the dark theme and 15 % in the light one, which keeps 7:1 on
  the background and on panels. The selected cell and row also have their solid outline or bar, so they
  do not depend on the tint.
- **The status bar** takes a tint of the database's colour. Here it stays plain.
- **Other tints behind text,** such as those of changed cells and of differences, are at most 15 % strong in
  the dark theme and 12 % in the light one. (Found while planning, like the next one.)
- **Environment and folder colours** are darker in the light theme. The badge of a colour the user picked
  keeps that colour and has normal text.

At 7:1 on white all colours are dark, so SQL colours are closer to each other in the light theme than
elsewhere. We keep 7:1, since that is what the theme is for; own colours are there for those who want
other ones.

## Theme files

- The themes folder is watched while SaveSlot runs, with the watcher that DDL folders use. Changes are taken
  in every half second, and the files are read off the UI thread.
- The phase doc wants to share the workspace's watcher. We do not: the themes folder is not in the
  workspace, and sharing would only tie the two together.
- If the folder does not exist yet, watching starts when **Open themes folder** creates it or when Settings
  opens. SaveSlot does not create it at start.
- **Changed or new file:** its themes are replaced or added. If one is in use, the app changes at once.
  Settings, if open, shows the new list and keeps what the user has chosen but not saved.
- **Broken file** (not readable, too large, not a theme set, or a set without themes): every theme of its last good version stays.
  One notice names the file and the reason. More saves with the same fault add no further notice, and once
  the file is good again the notice goes. Settings lists the fault as long as it is there, and says that
  the last good version is in use.
- The last good version lives in memory. If the file is still broken at the next start, the default theme
  is used, with a notice if the missing theme is the chosen one.
- **Deleted file, or a theme renamed in it:** the theme goes. If it was in use, the default for that mode
  takes over and a notice says so. The choice in Settings stays, so the theme is back as soon as the
  file is. An editor that saves by deleting and writing again must not cause this notice: a file counts as
  deleted only if it is still gone at the next look, half a second later.
- Names already taken are refused, as today. That now includes the two new names.

## Following the system

With **System** chosen:

- At start the app takes the system's mode. The remembered switch is no longer kept or read, so someone
  who once used the shortcut may start in the other mode after this update. The changelog says so.
- When the system changes, the app changes with it, using the light or dark theme from Settings.
- Ctrl/Cmd+Alt+T switches for now: until the system next changes, or SaveSlot restarts. Saving Settings
  no longer ends it, unless the Theme choice itself was changed.

With **Light** or **Dark** chosen nothing changes: the system is ignored, and the shortcut changes the
setting. On a Linux desktop that does not report its mode, the app keeps the one it started with; the user
docs say so.

## SQL colours

### What can be changed

These names go in the file and are frozen in v0.10. Names are split by kind **(owner)**.

| In the file | Shown as | Covers |
|---|---|---|
| `keyword` | Keywords | |
| `table` | Tables and views | also `WITH` names and tables the script creates |
| `column` | Columns | also keys inside JSON |
| `alias` | Aliases | |
| `function` | Functions | |
| `string` | Strings | |
| `number` | Numbers | |
| `comment` | Comments | |
| `parameter` | Parameters | also variables in PL/pgSQL |
| `error` | Error underline | |

A colour applies wherever SaveSlot shows code: the editor, reviews, source tabs, the diff view and, where
the parts are the same, JSON. If a theme gives tables and views different colours, they stay different
until the user sets `table`.

### In `settings.toml`

```toml
[editor.colors.dark]
string = "#4fd1c5"

[editor.colors.light]
string = "#0f6b66"
```

- Light and dark have a set each, because a colour that reads well on black often does not on white.
- Only changed colours are in the file; a set without any has no section. The form is `#rrggbb`.
- An unknown name or a colour that cannot be read is skipped, kept in the file and named in the log. It
  must not cost the user their other settings.
- Saving keeps comments and order in these sections, and a reset removes the line. Today's saving does
  neither for a section inside a section, so it has to learn both.
- The version of the file stays 2. SaveSlot 0.9 ignores the sections and leaves them in the file.

### In Settings

A group **SQL colours** on the **Editor** page, as in the mock-up **(owner)**:

- **Colours for:** Dark themes or Light themes. It opens on the mode in use.
- One row per part: name, swatch, the colour as text, and **Reset** if it was changed. Both the swatch and
  the text can be used to change it. **Reset all** is for the mode shown.
- A preview beside the rows: the same short script always, on the background of the theme chosen for that
  mode, with each part in it, including a misspelt name with the error underline.
- **Hard to read:** below 4.5:1 against that background (3:1 for the underline) a line under the preview
  names the part. It is a warning only.
- Like all of Settings this is a draft. **Save** applies it at once, without a restart.
- Rows have names for screen readers, and everything works with the keyboard.

## How it fits together

- **`saveslot-store`:** the colours in the settings, and saving nested sections.
- **`saveslot-app::theme`:** the two palettes, the last good version of each file, and one function that
  puts own colours on a theme. The app and the preview both use it, so they cannot differ. Own colours never
  go into the catalogue: a theme's tile in Settings shows the theme itself.
- That function always starts from the theme's own editor colours, or the library's for that mode if the
  theme has none. This also mends the leftover colours named above, and is what makes a reset work.
- **The main window** listens for a change of the system's mode and starts the watcher, which Settings can
  start as well.
- Contrast is worked out in one place, used by the page and by the tests.

## Risks

- **Colours written in the code, outside the palettes** (tints for changed cells, environment colours, the
  diagram, plans) may fall short of 7:1 on the new themes. The builder lists the places where text sits on
  a tint, adds them to the contrast test where they can be computed, and looks at the rest in the app.
- **A half-written file.** Reading may see part of a save. It counts as broken only if it still is at the
  next look.
- **System changes** can only be fully checked by hand, on a real desktop.

## Done when

- Unit: both themes against the rule, including selected text, striped and hovered rows, badges and engine
  icons; own colours change only their part, and a reset gives back the theme's; a theme without editor
  colours gets the library's; bad names and colours are skipped and kept; saving keeps comments and removes
  a reset colour.
- UI: a theme file changed on disk applies without a restart; a broken one keeps the last good look, gives
  one notice, and recovers; delete and write again gives no notice; a deleted theme in use falls back and
  comes back; Settings open meanwhile keeps its draft.
- UI: **System** follows a change; the shortcut holds until the next one; **Light** and **Dark** ignore it.
- UI: change, reset and save a colour; the editor and the diff view show it; light and dark stay apart.
- By hand, in a real window: both themes across the main screens, and the system's switch on macOS.
- ADR-103 (own colours on top of a theme and their frozen names, the last good version, what **System**
  means), `docs/user/settings.md`, `docs/user/customization.md`, `docs/user/sql-editor.md` and
  `CHANGELOG.md` are updated.

## Left to the builder

Names of types, which picker the swatch opens, the preview script, and wording beyond what is quoted here.
