# ADR-103: Own SQL colours lie on top of any theme, and a broken theme file never takes the look away

- **Status:** Accepted (v0.10). Adds to ADR-014 (theme catalogue) and ADR-081 (pixel themes).

## Context

Changing one colour of the SQL editor meant copying a whole theme. A change to a theme file showed only when Settings was opened again, and a mistake in it threw the theme out. "System" looked at the system once, at the start, and a switch by the shortcut was remembered over it. No theme was made for people who need strong contrast.

## Decision

1. **Own colours are kept apart from themes.** `settings.toml` holds only what the user changed, in `[editor.colors.dark]` and `[editor.colors.light]`, as `#rrggbb`. One function lays them over a theme just before it is applied; the preview in Settings uses the same one. The catalogue never holds them.
2. **The names are frozen:** `keyword`, `table`, `column`, `alias`, `function`, `string`, `number`, `comment`, `parameter`, `error`. An entry that cannot be used costs only itself: the other settings are read, and the entry stays in the file.
3. **A theme without editor colours gets those of the library's default theme.** The library would keep the ones of the theme before.
4. **The last good version of a theme file stays in use.** A file that is broken or gone is looked at a second time, half a second later, because many programs save by deleting and writing anew. Only then is it a fault. A file without any theme counts as broken: a half-written one can look like that. Each fault is told once and its notice goes away when it is over.
5. **The folder is watched at its real place,** since a link to a folder of dotfiles reports nothing itself. A linked file inside the folder reports nothing either, so Settings also reads the folder when it opens. SaveSlot does not make the folder. A missing one is watched from when Settings opens or the user opens it from there. Pointing the link elsewhere reports nothing, so SaveSlot looks twice a second whether the folder is still the same one, by its real path and the time it was made.
6. **System means the system.** The mode follows it at the start and while SaveSlot runs. Ctrl/Cmd+Alt+T switches until the system changes, and is not remembered. With Light or Dark chosen, the shortcut still changes the setting.
7. **High contrast is 7:1 for text and 3:1 for borders and icons,** checked by tests against everything a text can sit on.
8. **Every tint goes through `theme::tint`,** and the colours of environments and folders through `theme::env_color` and `theme::folder_color`. On the high-contrast themes a tint is at most 15 % (dark) or 12 % (light) and opaque, so that tints on top of each other do not add up. A border fainter than its colour goes through `theme::edge`, which gives it in full on high contrast, and the explorer's icons keep the theme's colours there. New code must use them.

## Rejected

- **Named colour schemes, as in DataGrip.** A second system of themes to keep.
- **Sharing the watcher of the open workspace.** The themes folder is watched without a workspace too, and a watcher costs little.
- **4.5:1 for SQL in the light high-contrast theme.** Colours would be easier to tell apart, but the theme would not be what its name says.
- **Hiding the transparency slider of the colour picker.** It is part of the library. A colour is taken without its transparency instead.

## Consequences

- At 7:1 on white all colours are dark, so SQL colours are closer to each other in the light high-contrast theme.
- A desktop on Linux that does not report its mode counts as light.
- The library keeps the fonts and shadows of the theme before when the next one sets none, so SaveSlot fills them in with those it started with.
- A theme file that names no text colour for its buttons gets black or white where the library's choice, the theme's text colour, is below 4.5:1 on them. A colour the file names is never changed.
- An own error colour also colours the messages on errors, so Settings warns about both.
- SaveSlot 0.9 ignores the colours and leaves them in the file.
