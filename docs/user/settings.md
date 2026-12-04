# Settings and shortcuts

Open **Settings** from the toolbar, the application menu (macOS), or Ctrl/Cmd+`,`. Values are saved to `settings.toml` in the config folder (the dialog has a button to open it). Out-of-range values are corrected when you save.

| Setting | What it does | Applies |
|---|---|---|
| Theme | System, light or dark | immediately |
| Interface size | 100–200 % | immediately (fixed-size labels don't scale) |
| Rows per page | table viewer page size (50–5,000) | tabs opened afterwards |
| Max rows in query results | default row cap (100–100,000) | query tabs opened afterwards |
| NULL is shown as | text shown for NULL in grids | immediately |
| Session time zone | `TimeZone` of database sessions, e.g. `UTC`, `Europe/Berlin` | new connections |
| Sessions per connection | metadata session limit (2–32) | next connection |
| Statement timeout | seconds, 0 = off; not applied to exports | new connections |
| History size | newest N statements kept | next start |
| Log level | `error` … `trace` | next start |

**Clear history…** deletes every saved statement after a confirmation.

## Keyboard shortcuts

Press **F1** (or Ctrl/Cmd+`/`) for the list of every shortcut, grouped by where it works. You can add your own in `settings.toml`:

```toml
[keybindings]
"ctrl-alt-q" = "NewQueryTab"
```

The value is an action name as used by the shortcut list (`NewQueryTab`, `ToggleTheme`, `ExportData`, …). Entries with an unknown action or an invalid key are skipped and logged. Custom shortcuts work everywhere (they are not tied to a focus area).

`saveslot --perf` prints a timing summary (connect, tree load, describe, page fetch, query, export) when the app quits.
