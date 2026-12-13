# ADR-015: Classic themes and a hue for the SaveSlot pastel themes

- **Status:** Accepted. Supersedes ADR-014's embedded `themes/saveslot.json`.

## Context
Users asked for the well-known colour schemes as built-ins, and for a way to choose the colour of the SaveSlot pastel themes in both light and dark mode. With a static JSON file the pastel themes cannot follow a hue. Hand-writing about 100 theme keys for each of 15 themes would let the themes drift apart.

## Decision
- **One mapping:** each theme is described by a small `Palette` in `saveslot-app/src/theme/palette.rs`: background, surface, three raised shades, border, text, muted text, chrome, primary (with hover/pressed), text on primary and on status colours, seven role accents for status and for syntax, and the keyword colour. `Palette::to_config` maps it onto gpui-component's theme keys and highlight styles. It starts from the library's default theme of the same mode, so keys it doesn't set keep sane values. Every built-in styles the same parts the same way, and a fix to the mapping fixes all of them.
- **Pastel from a hue:** `palette::pastel(hue, dark)`:
  - The neutrals are tinted with the hue at low saturation. The primary and the keyword colour are a pastel of the hue (dark: HSL 75 %/81 %; light: 80 %/86 %, with dark text).
  - **Amended (v0.7):** in the dark theme the neutrals are no longer tinted. The background is black and the panels grey (saturation 0), and the hue colours only the primary and the keyword colour. The light theme is unchanged.
  - The status and syntax accents keep fixed hues (red 355°, amber 45°, green 145°, …), so the meaning of red, amber and green never depends on the user's hue.
  - In light mode the status and syntax colours are deep tones (≈ 40 % lightness), because the app uses them as text.
- **Setting:** `general.pastel_hue` (degrees, default 250 = lavender, taken modulo 360) applies to both pastel themes. Settings offers 12 preset swatches and a numeric field. The catalogue regenerates only the two pastel entries when the hue changes.
- **Classic themes (13):** Solarized Light/Dark, Gruvbox Light/Dark, One Light/Dark, Catppuccin Latte/Mocha, GitHub Light/Dark, Nord, Dracula, Tokyo Night. Colours are taken from each project's published palette. All of these projects are MIT-licensed, and only colour values are used, no files. Where a scheme has no exact shade for a role (raised hover/pressed, chrome), a neighbouring shade from the same scheme is used. The primary's hover/pressed states are the primary at 90 %/80 % opacity.
- **Square corners** stay enforced after load (ADR-014); the generated themes also declare radius 0.

## Consequences
- 17 themes are built in (2 pastel, 13 classic, 2 plain library defaults). User theme files still load after them and cannot reuse their names.
- The classic themes are SaveSlot's interpretation of each scheme through the shared mapping, not pixel-exact ports.
- Adding a classic theme means adding one entry to `palette::classics()`. A unit test checks names are unique and colours are valid hex.
