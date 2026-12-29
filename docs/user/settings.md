# Settings and shortcuts

Open **Settings** from the toolbar, the application menu (macOS), or Ctrl/Cmd+`,`. Values are saved to `settings.toml` in the config folder (**Advanced → Configuration folder** opens it). Nothing changes until you click **Save**; **Cancel** or Escape discards your edits. Out-of-range values are corrected when you save.

| Setting | What it does | Applies |
|---|---|---|
| Theme | Dark (default), light, or System (follow the operating system, also while SaveSlot runs) | immediately |
| Light theme / Dark theme | which theme is used in each mode | immediately |
| SaveSlot Pastel hue | colour of the SaveSlot Pastel themes (preset swatches, or 0–359°) | immediately |
| Interface size | 100–200 % | immediately (fixed-size labels don't scale) |
| Reduce motion | Off (default). On: the loading, saving and other animations show as still pictures, and the splash screen is not played | immediately |
| Splash screen | On (default): SaveSlot plays its splash for about 5 seconds when it starts; any key or click skips it | next start |
| Editor font, size, line height, ligatures | the SQL editor's text (size scales with the interface size; empty font = default monospace) | immediately |
| SQL colours | your own colours for keywords, tables, strings and more; see [SQL colours](#sql-colours) | immediately |
| Rows per page | table viewer page size (50–5,000) | tabs opened afterwards |
| Max rows in query results | default row cap (100–100,000) | query tabs opened afterwards |
| NULL is shown as | text shown for NULL in grids | immediately |
| Session time zone | `TimeZone` of database sessions, e.g. `UTC`, `Europe/Berlin` | new connections |
| Foreign-key navigation opens a new tab | Off (default): **Go to referenced row** and **Show referencing rows** reuse the table's open tab. On: each opens a new tab | immediately |
| Map tiles under geometry, tile URL template, attribution | Off (default): maps make no network requests. On: the Map view downloads background tiles from the XYZ server you give; see [Maps](maps.md) for privacy | immediately |
| Sessions per connection | metadata session limit (2–32) | next connection |
| Statement timeout | seconds, 0 = off; not applied to exports | new connections |
| Idle transaction warning | minutes, 0 = never | consoles opened afterwards |
| Check schemas for outside changes | minutes, 0 = off; re-reads only schemas another client changed | immediately |
| History size | newest N statements kept | next start |
| Log level | `error` … `trace` | next start |
| PostgreSQL client tools folder | the folder holding `pg_dump`, `pg_restore` and `psql`; empty searches `PATH` and the usual install places (see [Dump and restore](dump-restore.md)) | next dialog |

The dialog has eight pages, listed on the left: **Appearance**, **Editor**, **Data**, **Connections**, **History**, **Keymap**, **External tools** and **Advanced**. Each setting has a short description under its name, and numbers show their unit with − and + buttons to step them.

- **Search** (top left) looks across every page, by name, description or key (`data.page_size`), and shows the matches grouped by page.
- A dot next to a setting's name means it differs from the default. The ↶ button beside it puts that one setting back; **Reset page** puts back every setting on the page. The sidebar counts the changed settings on each page.
- **Modified only** (bottom left) lists every setting that differs from the default.
- The footer counts your **unsaved changes**; **Save** is available once there is one.

Saving keeps your comments, key order and formatting in `settings.toml`; only changed values are rewritten.

**History → Clear history…** deletes every saved statement after a confirmation. **Advanced** also has buttons for the configuration and log folders, the list of shortcuts and About. **Export settings…** and **Import settings…** there take your setup to another computer; see [Export and import settings](customization.md#export-and-import-settings).

## Themes

Built-in themes:

| | Light | Dark |
|---|---|---|
| SaveSlot | SaveSlot Pixel Light (the default), SaveSlot Pastel Light | SaveSlot Pixel Dark (the default), SaveSlot Pastel Dark |
| High contrast | SaveSlot High Contrast Light | SaveSlot High Contrast Dark |
| Classic | Solarized Light, Gruvbox Light, One Light, Catppuccin Latte, GitHub Light | Solarized Dark, Gruvbox Dark, One Dark, Catppuccin Mocha, GitHub Dark, Nord, Dracula, Tokyo Night |
| Plain | Default Light | Default Dark |

**SaveSlot Pastel hue** recolours both SaveSlot Pastel themes: buttons, selection and SQL keywords follow the hue, and in the light theme the background tint does too. SaveSlot Pastel Dark always has a black background with grey panels. Pick a swatch, or type any hue in degrees (0 red, 120 green, 250 lavender, the default). Red, amber and green keep their meaning (errors, warnings, success) whatever the hue. The classic themes are not affected.

### High contrast

**SaveSlot High Contrast Light** and **SaveSlot High Contrast Dark** are for when other themes are hard to read. Text has a contrast of at least 7:1 with its background, and borders and icons at least 3:1. Tints are weaker, a selected cell has a clear outline, and the status bar has no colour of its own. In the light theme SQL colours are all dark, so they look more alike than in other themes.

A colour you picked for a connection yourself is shown as it is.

### SaveSlot Pixel

The SaveSlot Pixel themes are the default look: square controls, 2 px borders on SaveSlot's own toolbars, tab strip, status bar and connection list, stepped corners on its badges, connection entries and the selected tab, a 2 px underline on the selected Data / Structure / DDL / Info and result tabs, pixel icons, and a pixel font for SaveSlot's own short labels (buttons, tab names, section headers). Names and values from your database, SQL, error messages and input fields keep the normal fonts.

- **Going back:** pick **SaveSlot Pastel Light** or **SaveSlot Pastel Dark**, or any other theme, under **Light theme** and **Dark theme**. Every other theme looks exactly as it did before. If you were using a SaveSlot Pastel theme when you updated, including the old default you never changed, SaveSlot moved you to the matching pixel theme once and told you so; other themes you picked yourself were kept.
- **Regular font for labels** (Settings → Appearance) turns the pixel font off in the pixel themes if you find it hard to read. Icons and shapes stay pixel. It changes nothing in other themes.
- **Interface scale:** the pixel font is sharpest at 100 % and 200 %. In-between sizes look softer.
- **Your own themes** cannot be pixel themes, and a theme file that reuses the name *SaveSlot Pixel Dark* or *SaveSlot Pixel Light* is listed as a conflict.
- **Going back to an older SaveSlot:** 0.10 and later stop with an explanation and change nothing (see [Troubleshooting](troubleshooting.md#saveslot-cant-open-your-files)). For 0.7 or earlier: this version saves a newer settings file. The older version cannot read it, sets it aside (as `settings.toml.corrupt-` followed by a timestamp) and starts with default settings. Your settings are not lost: the set-aside file is in the same folder, but you would need to copy values back by hand.

### Light and dark

With Theme set to **System**, SaveSlot changes when your system does. Ctrl/Cmd+Alt+T switches between light and dark. With **System**, that lasts until your system changes or SaveSlot restarts. With **Light** or **Dark**, it changes the setting, so the app starts in the same mode next time.

On Linux, some desktops do not report whether they are light or dark. SaveSlot is then light with **System**. Choose **Dark** if you want it dark.

### Your own themes
1. In Settings → Appearance, click **Open themes folder** (`themes/` in the config folder).
2. Add a theme file (`.json`). The format is the gpui-component theme format: a set with a `name` and a `themes` list. Each theme has a `name`, a `mode` (`light` or `dark`) and `colors`. The default theme in the [gpui-kit repository](https://github.com/longbridge/gpui-kit) (`default-theme.json`) is a good starting point. Colours, fonts and shadows a file leaves out keep the library defaults. If it names no text colour for buttons, SaveSlot uses black or white where the theme's text could not be read on them.
3. Pick the theme under **Light theme** or **Dark theme**. Each theme is shown as a small preview of its background, text and accent colours.

Changes show as soon as you save the file, so you can keep it open beside SaveSlot. If a file breaks, SaveSlot says what is wrong and keeps the last good version until you mend the file or restart. If the theme you use is deleted, SaveSlot uses the built-in theme for that mode and returns to yours when the file is back.

- If a file in the themes folder is a link to a file elsewhere, SaveSlot sees changes when you open Settings.
- If you make the themes folder yourself while SaveSlot runs, open Settings once.

A theme file cannot change corners: the SaveSlot Pixel themes are square, and every other theme, your own included, uses 4 px rounded corners. A file that cannot be read or parsed, or has a theme without a name, is listed in Settings, and so is a theme that reuses an existing name; the rest still load. If the theme named in `settings.toml` is missing, SaveSlot tells you and uses the built-in theme for that mode.

## SQL colours

**Settings → Editor → SQL colours** changes single colours of SQL. They replace the theme's wherever SaveSlot shows code, and stay when you change the theme.

1. Choose **Dark themes** or **Light themes**. Each has colours of its own, because a colour that reads well on black often does not on white.
2. Click a swatch to pick a colour, or type it like `#4fd1c5`. The preview shows it on the theme you chose for that mode.
3. Click **Save**.

The ↶ beside a colour gives back the theme's. **Reset all** does so for the kind of theme on display. If one of your colours is hard to read on the background, a line under the preview says which. Another line tells you when error messages, which have the colour of the error underline, would be hard to read. You can still use such a colour. Colours cannot be see-through: SaveSlot ignores the picker's *Alpha*.

In `settings.toml` only the colours you changed are listed:

```toml
[editor.colors.dark]
string = "#4fd1c5"

[editor.colors.light]
string = "#0f6b66"
```

| In the file | Colours |
|---|---|
| `keyword` | keywords |
| `table` | tables and views, also `WITH` names |
| `column` | columns, also keys in JSON |
| `alias` | aliases |
| `function` | functions |
| `string` | strings |
| `number` | numbers |
| `comment` | comments |
| `parameter` | parameters, also variables in PL/pgSQL |
| `error` | the line under an error, and its message |

A name or colour SaveSlot does not understand has no effect and stays in the file. The log names it.

## Keyboard shortcuts

Press **F1** (or Ctrl/Cmd+`/`) for the list of every shortcut, grouped by where it works. Those you changed are marked.

**Settings → Keymap** has keymaps in the style of DataGrip and VS Code, and changes single shortcuts. See [Keymaps](customization.md).

`saveslot --perf` prints a timing summary (start, connect, object tree from the last time and from the server, describe, page fetch, query, export) when the app quits.

## Query parameters

`[parameters]` switches the notations a dialect recognises as query parameters (`<dialect>-colon-named`, `<dialect>-question-mark`, `<dialect>-dollar-brace`, with dialect `postgres`, `cockroachdb` or `sqlite`). Absent keys keep the defaults. See [query parameters](query-parameters.md).

## Files for the SQL editor

All of these are in the config folder. A workspace can have its own, which come first; see [Shared settings](workspaces.md#shared-settings).

| File | What it holds |
|---|---|
| `code-style.toml` | Formatter style |
| `inspections.toml` | Severity of each inspection, or `off` |
| `templates/*.toml` | Live templates, `[[template]]` with `abbreviation`, `body` with `$NAME$` placeholders, `context`, `[template.variables.NAME]` |
| `extractors/*.jinja` | Data extractors |

## Other files in the config folder

| File | What it holds |
|---|---|
| `keymap.toml` | [Shortcuts](customization.md#the-file-keymaptoml) you changed |
| `tools.toml` | [External tools](customization.md#the-file-toolstoml) |
| `themes/*.json` | [Your own themes](#your-own-themes) |
| `connections.toml` | Your connections, without passwords |
| `before-import/` | The files as they were before the last five [imports of settings](customization.md#import) |
