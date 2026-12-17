# Pixel themes: a tasteful retro look as the default

Status: proposed. Release: v0.8 (owner's decision; a new phase in `docs/phases/v0.8/`). Changes ADR-032 decision 3 (one control radius) for the pixel themes only; needs ADR-081.

## Why

SaveSlot is already retro in its name, its pixel logo and its eight pixel-art animations (ADR-057), but everything around them is a calm, modern IDE frame. The owner wants the whole app to look like a pixelated UI: tasteful, not gaudy, with videogame touches here and there. The personality should not stop at the splash screen, and the app must stay comfortable for long working sessions.

## Goals

- Two new built-in themes, **SaveSlot Pixel Dark** and **SaveSlot Pixel Light**, become the default themes.
- In those themes the app's frame looks pixelated: square controls, 2 px borders, stepped (notched) corners on SaveSlot's own chrome, pixel icons, and a pixel font for SaveSlot's own short labels.
- Data and SQL stay as legible as today.
- Videogame touches appear as pixel art at a few moments where the metaphor already fits.
- Switching back to today's look is one theme choice away: every existing theme keeps today's look exactly.

## Non-goals

- No pixel versions of the 13 classic or 2 pastel themes, and no separate "style" setting (model 1, chosen by the owner). Picking any non-pixel theme gives today's app unchanged.
- No change to the editor's or grid's fonts.
- No change to GPUI Kit's own components (approach 1, below). Library buttons, inputs, menus and popovers become square through the theme, not notched.
- No bitmap skins (image frames with bevels).
- No new animations beyond what the moments below need; animations stay out of lists, tree rows and grid cells (ADR-057).

## Anti-goals

- **Gaudy.** No glow, scanlines, CRT curvature, gradients, rainbow palettes, all-caps arcade text or bouncing motion. The test is: would it look at home next to a well-made modern indie game's menu, not an arcade cabinet.
- **Game words.** UI text stays plain (CLAUDE.md §4). No "Game saved", "Game over", "Press start", "Level up". Only the pictures play.
- **Readability loss.** If any value, name or SQL is harder to read than today, the design has failed even if it looks right.

## Decisions (made with the owner)

1. **Pixel labels, normal data (level B).** The pixel font is used for SaveSlot's own words only. Anything that comes from the user or the database stays in the normal UI or mono font.
   - Pixel font: buttons, strip tabs (*Data / Structure / DDL / Info*, *Output / Problems*), toolbar labels, menu headers, dialog titles, section headers, status-bar labels, badges (*prod*, *read-only*), empty-state headlines.
   - Normal font: table, column, schema, connection and profile names (including the tab titles that show them), cell values, SQL, error messages and body sentences, tooltips, input fields, tree rows.
   - Reason for the split (my call, accepted in conversation): names from the database can be long or in scripts a pixel font does not cover.
2. **Font: Departure Mono** (SIL Open Font License 1.1, Helena Zhang; v1.500). Chosen after a spike (below). Pixel-perfect at multiples of 11 px: labels at 11 px (`text::XS` is already 11 px), headings at 22 px.
3. **Model 1: pixel is a theme family.** The theme picker gains *SaveSlot Pixel Dark* and *SaveSlot Pixel Light*; `DEFAULT_DARK_THEME`/`DEFAULT_LIGHT_THEME` point at them. Whether the look is "pixel" is a property of the selected theme, not a separate setting.
4. **Approach 1: square, with notches where SaveSlot draws.** See Approaches.
5. **Plain words, pixel art only** for the videogame moments.

## Approaches considered

- **1. Square everywhere through the theme, stepped notches on SaveSlot's own chrome (chosen).** Pixel themes set radius 0 and 2 px borders via the existing palette mapping, so every library control turns square automatically. SaveSlot's builders in `ui.rs` (toolbar, badges, strip tabs, panels, the selected-cell cursor) draw a 2 px notch at each corner when the theme is pixel. Leaves the vendored GPUI Kit untouched, so upgrades cost nothing extra. Trade-off: library buttons and inputs are square but not notched; a small inconsistency up close.
- **2. Notches everywhere** by patching the vendored gpui-component (ADR-013) so its Button, Input, Popover, Tabs draw the notch. Rejected for now: the one-line vendor patch would grow to many files that must be re-applied on every GPUI Kit upgrade. Can be layered on top of 1 later.
- **3. Bitmap skins** (nine-slice pixel-art frames). Rejected: GPUI has no nine-slice image primitive, frames blur at in-between scales, every palette change means re-drawing art, and it leans gaudy.

## Design

### Visual language (pixel themes only)

- **Corners:** `radius`, `radius.lg`, `window.radius` = 0. SaveSlot-drawn surfaces get a stepped notch: the 2×2 px corner square is left out (background shows through). The window frame itself stays square.
- **Borders:** 2 px on surfaces SaveSlot draws: panels, toolbars, the tab strip, badges, strip tabs, the selected-cell cursor. GPUI Kit's own controls (buttons, inputs, popovers, menus) keep their 1 px border: the library hard-codes `border_1()` and has no border-width theme key, and approach 1 leaves it untouched. They still turn square through radius 0. (My call, following approach 1; 2 px library borders belong with approach 2.) Grid row separators stay 1 px.
- **Tab strip:** the editor tab strip sits on the chrome colour with a 2 px bottom border. The selected tab is a notched box with a 2 px border on top and sides, filled with the content background, overlapping the strip's bottom border by 2 px so it joins the content below. Unselected tabs have no box, muted text. Strip tabs (*Data / Structure …*) keep today's underline, 2 px accent, in the pixel font.
- **Selection:** the selected grid cell gets a 2 px accent outline (a pixel "cursor"); an edited, unapplied value is accent-coloured (as pending changes are shown today, in the accent).
- **Icons:** pixel icons (below) replace Lucide in pixel themes.
- **Type:** Departure Mono for label text at 11 px (`text::XS`) and 22 px headings; all other text unchanged.
- **Environment colour** keeps framing the work (ADR-032 decision 10): the status bar's top edge, the title-bar badge (badge text in pixel font).

### Palettes

Taken from the logo (`packaging/icons/saveslot-pixel-logo*.svg`): cream `#F6EFD9`, warm white `#FFFDF5`, sand `#CDBE93`, orange-red `#FF6B3D`, deep orange `#CF4420`, and a warm near-black.

- **Pixel Dark:** background warm near-black (`#14110F` in the conversation's mockups), surface `#1D1916`, raised `#26201C`, border `#3A322B`, text cream, muted sand, primary orange-red with near-black text, chrome a step darker than background.
- **Pixel Light:** cream "paper" background, warm white surfaces, ink near-black text, same orange-red primary (text on it near-black).
- **Status and syntax accents** keep fixed hues as in ADR-015 (red, amber, green, … never depend on the theme), tuned to sit with the warm neutrals and to pass contrast as text on the background. Exact values are the builder's, checked with the existing palette unit tests plus a contrast check (4.5:1 for text roles).
- Expressed as two `Palette` entries in `theme/palette.rs`, so `Palette::to_config` maps them like every other built-in.

### How a theme says "I am pixel" (builder's call within these rules)

- The pixel-ness travels with the theme, not with a setting. Today the catalogue holds `ThemeConfig`s and forces radius 4 after every load (`theme.rs`, `init_theme`). The forced-radius rule becomes: radius 4 for every theme except the pixel family, which keeps 0.
- The app needs one cheap query, e.g. `theme::is_pixel(cx) -> bool`, that the `ui.rs` builders, the icon lookup and the label-font helper read. How it is stored (a field on `Palette` carried into a SaveSlot global keyed by theme name, or a recognised key in the theme JSON) is left to the builder; user theme files cannot turn pixel mode on in this version (keeps the scope to the two built-ins).

### Pixel font

- Bundle `DepartureMono-Regular.otf` (≈ 50 KB) in `crates/saveslot-app/assets/fonts/` with its `LICENSE` (OFL 1.1 requires the licence to travel with the font), loaded once at start with `cx.text_system().add_fonts(...)`.
- One builder, e.g. `ui::label_font(el, cx)` or a `ui::label(text, cx)` element, applies the family when the theme is pixel. Screens use it for the words listed in decision 1; nothing else changes font.
- Label sizes stay on the 11/22 px grid.

### Interface scale

- The setting is a percentage from 100 to 200 today, applied through rems.
- With a pixel theme, labels are crisp at 100 % (11 px) and 200 % (22 px). In-between scales soften the pixel font (seen in the spike at 12–14 px).
- **My call:** keep the setting continuous for all themes; with a pixel theme, Settings shows a one-line note that 100 % and 200 % are the sharpest. Not snapping avoids a setting that behaves differently per theme.

### Readable label font (escape hatch)

- A setting *Use the regular font for labels* (off by default), shown only meaningful with a pixel theme: labels use the normal UI font; corners, borders, icons and art stay pixel. For people who find the pixel text hard to read.

### Icons

- Base set: **Pixelarticons** (MIT, Gerrit Halfmann, github.com/halfmage/pixelarticons), 24 px grid, about 1,000 icons, named much like Lucide.
- Of the 110 Lucide icons SaveSlot uses (`IconName::*` across `saveslot-app/src`): about 40 match a Pixelarticons name directly, about 30 have a close relative (e.g. `circle-check` → a `check` in a box, `folder-open` → `folder`, `refresh-cw` → `refresh`), and about 40 need a substitute or a new drawing (database-specific ones such as `table`, `table2`, `columns3`, `rows3`, `key-round`, `sigma`, `funnel`, `layers`, `network`, `workflow`, `waypoints`, `square-function`, `parentheses`, `case-sensitive`).
- New drawings use the same 24 px grid and stroke weight as Pixelarticons, and the existing animation art's style for anything SaveSlot-specific.
- One lookup, `ui::icon(IconName, cx)` (or similar), returns the pixel SVG for the pixel themes and the Lucide icon otherwise. Every call site that builds an `Icon` from an `IconName` goes through it; a unit test checks every `IconName` the app uses has a pixel mapping (so a new icon cannot silently fall back).
- SVGs are bundled through an asset source layered over `gpui_kit::assets::AllAssets`. Icons render at integer multiples of their grid where the layout allows (16 px icons are drawn from a 16-grid variant or scaled 2/3 only if it stays crisp; the builder decides per size after looking).
- `NOTICE`/third-party licence listing gains Pixelarticons (MIT) and Departure Mono (OFL).

### Videogame moments (pixel art only, plain words)

All use existing ADR-057 animations or new ones baked the same way (`scripts/make-animations.py`). Copy stays as today.

| Moment | Where | Art |
|---|---|---|
| Save slots | Connection list (start screen) | Each connection row is a notched box with a 2 px border and 4 px gap to the next, like a save-slot list: the engine tile on the left as the slot's picture, the name and host in the normal font, the environment stripe on the left edge as today, the selected row's border in the accent colour. No new animation. |
| Saving | Applying changes | Existing *saving → saved* animations, unchanged. |
| Empty tab | No tab open / empty result | Existing *empty* art and splash mark, styled as a quiet title screen (centred mark, 22 px pixel headline, plain sentence, primary action). |
| Error | Failed view / connection | Existing *error* animation (plays once, ADR-057). |

These moments look the same in non-pixel themes as today, except where the pixel frame (notches, font) applies.

### Unchanged

- Every non-pixel theme renders exactly as today (radius 4, Lucide icons, system font). A UI test proves the radius rule and icon choice for one pixel and one non-pixel theme.
- Grid, editor, data and SQL fonts; layout heights (toolbar 38, tab 32, footer 26 px); spacing grid; button roles; key bindings.
- The Recent actions panel's earlier "no pixel fonts" note (`2026-12-17-recent-actions-redesign-design.md`) is superseded for pixel themes only: its labels follow decision 1 like every other screen.

## Spike done (font)

Throwaway GPUI window (scratchpad, not in the repo), same pinned `gpui-kit` and vendored component, scale factor 1, captured under XWayland:

- Departure Mono: crisp and readable at 11 and 22 px; slightly soft at 12–14 px.
- Silkscreen: crisp at 16 px; all capitals, reads as arcade; uneven off-grid.
- Pixelify Sans: blurry at 11–14 px; "12 ms" reads as "18 ms". Rejected.
- All three covered é, ü, …, —, ·.
- Not checked: native Wayland rendering on the owner's screen beyond their own look, and fractional display scales.

## Documentation, decisions, changelog

- **ADR-081:** pixel theme family; radius rule per theme family; pixel label font rule (SaveSlot's words vs. user data); icon lookup; Departure Mono and Pixelarticons (licences). States it amends ADR-032 decision 3 and extends ADR-015.
- `docs/user/`: the themes page (or settings page) describes the pixel themes, how to go back to the classic look, the readable-label-font setting and the sharp scales.
- `CHANGELOG.md`: user-visible lines under *Added*/*Changed* (new default look and how to switch back); bundled font and icon set under *Internal*.
- **Settings migration (owner's decision):** users still on the default pastel themes move to the pixel themes once; users who picked any other theme keep it.
  - `SETTINGS_VERSION` goes from 1 to 2. Loading a version-1 file maps `light_theme = "SaveSlot Pastel Light"` → *SaveSlot Pixel Light* and `dark_theme = "SaveSlot Pastel Dark"` → *SaveSlot Pixel Dark*, each slot on its own (a user with pastel light and Nord dark gets pixel light and keeps Nord), then saves as version 2. Other names are untouched.
  - When either slot was moved, the app shows a one-time notice: the look has changed, and *Settings → Appearance* brings the pastel themes back. It says this in plain words and is not shown again.
  - Store unit tests cover both slots, the mixed case, the untouched case and that a version-2 file is not migrated again.

## Left to the builder

- Exact palette values within the rules above, and contrast checks.
- How "is pixel" is stored and queried; the notch drawing technique in GPUI (e.g. four 2 px corner squares in the parent's background, or a custom-painted border).
- Which call sites need the label helper (guided by decision 1); order of screens.
- Icon substitutes vs. new drawings for the ~40 unmatched icons, and small-size icon variants.
- Splitting the work into phases or subphases in `docs/phases/`.
