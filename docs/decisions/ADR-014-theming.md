# ADR-014: Theming: own theme catalogue, pastel built-ins, dark by default, square corners

- **Status:** Accepted. The built-in themes are now generated in code, and the classic schemes and the pastel hue were added: see ADR-015.

## Context
SaveSlot used gpui-component's stock light and dark themes and offered only System / Light / Dark. We want a theming system (built-in themes plus user theme files), a pastel look, dark as the default, and no rounded corners.

## Decision
- **Format:** themes are gpui-component theme sets (JSON, `ThemeSet` / `ThemeConfig`). Users can start from an existing theme, and every component reads the same colours.
- **Catalogue:** `theme::ThemeCatalog` (a GPUI global in `saveslot-app`) holds, in order:
  1. the built-ins embedded from `crates/saveslot-app/themes/saveslot.json` (SaveSlot Pastel Dark / Light);
  2. gpui-component's Default Light / Dark;
  3. the user's `*.json` files in `<config>/themes/`.

  A name that already exists is skipped and reported, so a file cannot silently replace a built-in. Unreadable or invalid files are reported in Settings, never fatal. `saveslot-store` reads the files (with a 1 MiB cap); `saveslot-app` parses them, because the format belongs to the UI toolkit.
- **Not `ThemeRegistry`:** the library's registry drops themes loaded from code whenever it reloads its directory, and its file watcher would reload outside our control. The catalogue is re-read each time Settings opens, which is enough for picking a newly added file.
- **Selection:** `settings.toml` gains `general.light_theme` and `general.dark_theme` (theme names; blank or over-long names fall back to the built-ins). `theme::set_dark` installs both named themes on the `Theme` global and loads the requested mode; a missing name falls back to the built-in for that mode.
- **Dark by default:** `general.theme` now defaults to `dark`. With an explicit Light/Dark setting, the toggle (`ToggleTheme`) writes the setting to `settings.toml`, so the choice survives a restart; with `system` it still uses the remembered toggle in `state.json` (no longer since ADR-103: `system` follows the operating system, and the toggle is not remembered). Existing `settings.toml` files that set `theme` keep their value.
- **Square corners:** after any theme loads, `radius`, `radius_lg` and `window_radius` are forced to 0. gpui-component derives `radius_full` and the other radius tiers from `radius`, so pills and badges square off too. The built-ins also declare radius 0. The app's own `rounded_*` styling was removed.
- **Palette:** the dark theme uses pastel accents (lavender primary, sky, mint, peach, pink, butter, rose) on a muted indigo-grey base. In the light theme the accents stay pastel, but status colours (danger, warning, success, info) and syntax colours use deeper tones of the same hues. The app uses them as text colours, and pale pastels on near-white would be unreadable. Each built-in carries its own syntax highlighting, because gpui-component keeps the previous highlight theme when a theme has none. Environment-tag colours were softened to match.

## Consequences
- Users who never set `theme` start in dark mode after upgrading (previously: the OS appearance).
- Theme files can change colours, fonts and shadows, but not corner radius.
- Opening Settings reads the themes folder on the UI thread. The files are small and capped at 1 MiB, the same trade-off as saving `settings.toml`.
