# Pixel themes Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** two built-in *SaveSlot Pixel* themes (dark, light) with square controls, 2 px chrome borders, stepped notches, pixel icons and Departure Mono labels become the default, while every other theme keeps today's look.

**Architecture:**
- The pixel family is two more `Palette`s in `theme/palette.rs` with radius 0. `theme::is_pixel(cx)` answers "is the live theme pixel?" from the live theme's name.
- `ui.rs` builders read it for 2 px borders, notches and the label font.
- Icons switch through GPUI Kit's `set_icon_resolver` hook (`icons/x.svg` → `icons/pixel/x.svg`) and a SaveSlot asset source layered over `AllAssets`. No icon call site changes, and the library's own icons switch too.
- Existing pastel users move once through a settings format v1 → v2 migration in `saveslot-store`.

**Tech Stack:** Rust 2024, GPUI Kit `=0.12.0` (vendored gpui-component, untouched), Departure Mono 1.500 (OFL 1.1), Pixelarticons (MIT).

**Spec:** `docs/superpowers/specs/2026-12-17-pixel-theme-design.md`

## Global Constraints

- Every non-pixel theme renders exactly as today: radius 4 (`CONTROL_RADIUS`), Lucide icons, system UI font, 1 px borders.
- Pixel font only for SaveSlot's own short words (spec decision 1). Names and values from the user or the database, SQL, sentences, tooltips, inputs and tree rows keep the normal fonts.
- Pixel label sizes: 11 px (`text::XS`) and 22 px headings. No other pixel-font size.
- UI copy is plain, with no game words (spec anti-goal). New UI text follows the file's existing pattern: Fluent in `locales/en-US.ftl` where the screen already uses it, otherwise the literals the settings rows use.
- No change to `vendor/gpui-component` (approach 1). Library controls keep their 1 px border.
- Animations stay out of lists, tree rows and grid cells (ADR-057).
- No `unwrap`/`expect` on file, settings or asset data. `expect` only for invariants, with the invariant in the message.
- `saveslot-app` gets no tokio and no `EngineKind` branching. Run `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `./scripts/check-deps.sh` and `cargo test --workspace`. Run the UI suites twice.
- `CHANGELOG.md` gets a line in the same change as each task (CLAUDE.md §1).
- **Do not commit unless the owner has asked for commits in this run** (CLAUDE.md). Each task ends with a checkpoint instead.
- Downloading third-party files (Pixelarticons) needs the owner's OK at that step, naming the file, source and size.

## Review Focus

1. **Switching theme at run time** (pixel ↔ Nord, light ↔ dark) must switch icons, label font, radius and borders without a restart. GPUI caches SVGs by path, so a stale icon set is the likely bug. Pinned by the UI test in Task 4 (`switching_to_a_classic_theme_switches_icons_back`).
2. **A user theme file called "SaveSlot Pixel Dark"** must not turn pixel mode on or replace the built-in. The catalogue already refuses taken names; pinned by a test in Task 1.
3. **Settings files from the previous version:** mixed slots (pastel light with Nord dark), no theme keys, an already-migrated v2 file, and a v1 file that is never saved again. The notice must show once, not on every start. Pinned by the store tests in Task 6 (the migrated file is written back).
4. **The regular-label-font setting with a non-pixel theme** must change nothing. With a pixel theme it must remove every pixel-font use, while icons and shapes stay pixel. Pinned by the truth-table test in Task 2.
5. **The light pixel theme's contrast:** cream paper with sand muted text and an orange primary is where a text role most likely drops under 4.5:1. Pinned by the contrast test in Task 1, for both pixel palettes.

---

### Task 1: Pixel palettes in the catalogue, and `is_pixel`

**Files:**
- Modify: `crates/saveslot-store/src/settings.rs` (theme name constants only; defaults unchanged here)
- Modify: `crates/saveslot-store/src/lib.rs` (re-export the constants)
- Modify: `crates/saveslot-app/src/theme/palette.rs`
- Modify: `crates/saveslot-app/src/theme.rs`
- Modify: `CHANGELOG.md`

**Interfaces:**
- Produces:
  - `saveslot_store::PIXEL_LIGHT_THEME: &str = "SaveSlot Pixel Light"`, `saveslot_store::PIXEL_DARK_THEME: &str = "SaveSlot Pixel Dark"`, `saveslot_store::PASTEL_LIGHT_THEME: &str = "SaveSlot Pastel Light"`, `saveslot_store::PASTEL_DARK_THEME: &str = "SaveSlot Pastel Dark"`. `DEFAULT_*_THEME` stay equal to the pastel names until Task 6.
  - `Palette.pixel: bool` (false for pastel and classics).
  - `palette::pixel(dark: bool) -> Palette`.
  - `theme::is_pixel_name(name: &str) -> bool`, `theme::is_pixel(cx: &App) -> bool` (reads `Theme::global(cx).theme_name()`).

- [ ] **Step 1: Write the failing tests** in `palette.rs` tests and `theme.rs` tests:
  - `pixel_palettes_use_the_logo_colours`: `pixel(true).bg == "#14110f"`, `pixel(true).fg == "#f6efd9"`, `pixel(true).muted == "#cdbe93"`, `pixel(true).primary == "#ff6b3d"`, `pixel(false).primary == "#ff6b3d"`; both have `pixel == true`; their names equal `PIXEL_DARK_THEME`/`PIXEL_LIGHT_THEME`.
  - `pixel_text_roles_pass_contrast`: for both pixel palettes, `contrast(fg, bg)`, `contrast(muted, bg)`, `contrast(on_primary, primary)`, `contrast(status.red|yellow|green|blue, bg)` are each ≥ 4.5. `contrast` is a `#[cfg(test)]` helper computing the WCAG relative-luminance ratio from `#rrggbb`.
  - `the_pixel_themes_are_square_and_the_rest_keep_the_control_radius` (theme.rs): in `catalog(Vec::new())`, `resolve(PIXEL_DARK_THEME, true)` has `(radius, radius_lg, window_radius) == (Some(0), Some(0), Some(0))`, and so does the light one. `resolve("Nord", true)` and both pastel themes keep `Some(CONTROL_RADIUS.into())`.
  - `a_user_file_cannot_claim_a_pixel_name`: a theme file with a theme named `PIXEL_DARK_THEME` lands in `problems`, and `resolve(PIXEL_DARK_THEME, true).colors.background` is still the built-in one.
  - `is_pixel_name_matches_only_the_two_built_ins`: true for both pixel names; false for the pastel names, `"Nord"`, `"SaveSlot Pixel Dark (copy)"` and `""`.
  - Extend `changing_the_pastel_hue_regenerates_only_the_pastel_themes` with: the pixel dark primary is unchanged after `set_pastel_hue(120)`.

- [ ] **Step 2: Run them to verify they fail**
  Run: `cargo test -p saveslot-app theme::`
  Expected: compile errors (`pixel`, `is_pixel_name` and the constants undefined).

- [ ] **Step 3: Implement**
  - Constants in `settings.rs` next to `DEFAULT_*_THEME`, re-exported from `lib.rs`.
  - `palette::pixel(dark)`:
    - Dark neutrals: bg `#14110f`, surface `#1d1916`, raised `#26201c`, border `#3a322b`, fg `#f6efd9`, muted `#cdbe93`, chrome `#0e0c0a`.
    - Light neutrals: bg `#f6efd9`, surface `#fffdf5`, ink fg near-black `#14110f`, muted chosen to pass the contrast test (a darkened sand), border a mid sand.
    - Primary `#ff6b3d` with on_primary `#14110f` in both modes, and hover/pressed at 90 %/80 % opacity as the classics do.
    - Status and syntax keep fixed hues (red, amber, green, blue, …); pick values that pass the contrast test.
    - Keyword: deep orange `#cf4420` in light mode, primary in dark mode.
  - `Palette::to_config` writes `radius` and `radius.lg` as `0` when `self.pixel`, else `CONTROL_RADIUS`.
  - `ThemeCatalog::build` adds the two pixel palettes **after** the two pastel ones and before the classics. `set_pastel_hue` rewrites slots 0 and 1, so the pastel slots must keep their indices.
  - `init_theme`'s forced radius becomes `0` when `is_pixel_name` of the loaded theme's name, else `CONTROL_RADIUS`. `window_radius` stays 0.
  - Update the module docs of `theme.rs` and `palette.rs`: the pixel family is the one exception to ADR-032 decision 3.

- [ ] **Step 4: Run the tests to verify they pass**
  Run: `cargo test -p saveslot-app theme::` and `cargo test -p saveslot-store`
  Expected: PASS. Existing pastel and classic tests are unchanged and pass.

- [ ] **Step 5: Checkpoint.** Add to `CHANGELOG.md` under *Added*: "Two new themes, **SaveSlot Pixel Dark** and **SaveSlot Pixel Light**, with square controls in the SaveSlot logo's colours." Run fmt and clippy. Commit only if the owner asked.

---

### Task 2: Departure Mono and the label font switch

**Files:**
- Create: `crates/saveslot-app/assets/fonts/DepartureMono-Regular.otf`, `crates/saveslot-app/assets/fonts/DepartureMono-LICENSE.txt` (both from the release zip `DepartureMono-1.500.zip`, github.com/rektdeckard/departure-mono; already approved and downloaded for the spike, re-download into the repo with the owner's OK)
- Modify: `crates/saveslot-store/src/settings.rs` (`General.regular_label_font: bool`, default `false`)
- Modify: `crates/saveslot-app/src/theme.rs`, `crates/saveslot-app/src/ui.rs`, `crates/saveslot-app/src/main.rs`, `crates/saveslot-app/src/settings_view.rs`
- Test: `crates/saveslot-app/src/theme.rs` tests, `crates/saveslot-app/src/settings_ui_tests.rs`
- Modify: `THIRD-PARTY-NOTICES.md`, `CHANGELOG.md`

**Interfaces:**
- Consumes: `theme::is_pixel(cx)`, `is_pixel_name` (Task 1).
- Produces:
  - `ui::PIXEL_FONT: &str = "Departure Mono"`.
  - `ui::load_fonts(cx: &mut App)`: adds the embedded OTF through `cx.text_system().add_fonts`, logging `tracing::warn!` on failure and never panicking.
  - `theme::pixel_labels(cx: &App) -> bool` = `is_pixel(cx) && !regular_label_font` (false without `AppState`).
  - `ui::label_font<E: Styled>(el: E, cx: &App) -> E`: when `pixel_labels`, sets `.font_family(PIXEL_FONT).text_size(text::XS)`; otherwise returns `el` unchanged.
  - `ui::heading_font<E: Styled>(el: E, cx: &App) -> E`: when `pixel_labels`, sets `.font_family(PIXEL_FONT).text_size(rems(22. / 14.))`; otherwise `el` unchanged.

- [ ] **Step 1: Write the failing tests**
  - `pixel_labels_follow_the_theme_and_the_setting` (in `settings_ui_tests.rs`, using `ui_tests::setup` and `open`): a truth table over (pixel dark theme, Nord) × (`regular_label_font` false, true). Only (pixel, false) is true.
  - `departure_mono_is_available_after_load_fonts`: after `ui::load_fonts(cx)`, `cx.text_system().all_font_names()` contains `"Departure Mono"`.
  - In `settings_ui_tests.rs`, extend `saving_settings_persists_applies_and_clamps`: setting `regular_label_font = true` round-trips through `store.load_settings()`.

- [ ] **Step 2: Run them to verify they fail**
  Run: `cargo test -p saveslot-app pixel_labels departure_mono saving_settings`
  Expected: compile errors (functions and field undefined).

- [ ] **Step 3: Implement**
  - Embed the font with `include_bytes!` in `ui.rs` and call `ui::load_fonts(cx)` in `main.rs` right after `gpui_kit::init(cx)`. Call it in the UI test `setup` too, so tests see the font.
  - Add the settings row `general.regular_label_font` on `Page::Appearance`, group "Interface":
    - title: "Regular font for labels";
    - description: "With a SaveSlot Pixel theme, show buttons, tabs and headers in the regular font instead of the pixel font."
    - The switch follows the `reduce_motion` pattern. `apply` calls `cx.refresh_windows()` so it takes effect at once.
  - Change the `general.ui_font_percent` row's description to: "Scales all text and controls. With a SaveSlot Pixel theme, 100 % and 200 % are the sharpest."
  - Add a *Fonts: Departure Mono* section to `THIRD-PARTY-NOTICES.md` with the copyright line and the full OFL 1.1 text.

- [ ] **Step 4: Run the tests to verify they pass**
  Run: the same command. Expected: PASS.

- [ ] **Step 5: Checkpoint.** Add to `CHANGELOG.md`:
  - under *Added*: "Setting **Regular font for labels** (Settings → Appearance), for the pixel themes."
  - under *Internal*: "Departure Mono (OFL 1.1) bundled."

  Commit only if the owner asked.

---

### Task 3: Pixel shapes in the shared builders

**Files:**
- Modify: `crates/saveslot-app/src/ui.rs`
- Test: `crates/saveslot-app/src/ui.rs` (`#[cfg(test)] mod tests`, GPUI `TestAppContext`)
- Modify: `CHANGELOG.md`

**Interfaces:**
- Consumes: `theme::is_pixel`, `ui::label_font`, `ui::heading_font` (Tasks 1–2).
- Produces:
  - `ui::border_width(cx: &App) -> Pixels`: `px(2.)` in pixel themes, else `px(1.)`.
  - `ui::notch(el: Div, backdrop: Hsla, cx: &App) -> Div`: in pixel themes, makes `el` `.relative()` and adds four 2×2 px absolutely positioned squares in `backdrop` at its corners; otherwise returns `el` unchanged. Callers pass the colour of the surface behind `el`.
  - Changed builders (same signatures):
    - `toolbar`: bottom border `border_width`.
    - `badge`: radius 0, text through `label_font`, notched against the theme background.
    - `strip_tab`: label through `label_font`; selected underline `border_width` thick.
    - `empty_state_with_art`: title through `heading_font`.
    - `caption`, `separator`, `count`: unchanged.

- [ ] **Step 1: Write the failing tests.** Read the style refinements through `Styled::style()`:
  - `toolbars_have_a_two_pixel_border_only_in_pixel_themes`: with the pixel dark theme loaded, `ui::toolbar(cx).style().border_widths.bottom == Some(px(2.).into())`. With Nord, it is `Some(px(1.).into())`.
  - `notch_changes_nothing_outside_pixel_themes`: with Nord, `notch(div(), red, cx).style().position` is `None`. With pixel, it is `Some(Position::Relative)`.
  - `badge_text_is_pixel_only_in_pixel_themes`: the `font_family` refinement is `Some("Departure Mono")` with pixel and `None` with Nord.

- [ ] **Step 2: Run them to verify they fail**
  Run: `cargo test -p saveslot-app ui::tests`
  Expected: FAIL or compile error (`border_width`, `notch` undefined).

- [ ] **Step 3: Implement** the interfaces above. Fixed chrome heights stay 38/32/26 px: the 2 px border is drawn inside them.

- [ ] **Step 4: Run them to verify they pass.** Same command; PASS.

- [ ] **Step 5: Checkpoint.** Add to `CHANGELOG.md` *Internal*: "Shared builders draw 2 px borders, stepped corners and pixel labels in the pixel themes." Commit only if the owner asked.

---

### Task 4: Pixel icons through the icon resolver

**Files:**
- Create: `crates/saveslot-app/assets/icons/pixel/<lucide-name>.svg`, one per Lucide icon the app or the vendored library draws (≈ 110 app + those of the library's 55 not already in that set), plus `missing.svg` (stand-in).
- Create: `crates/saveslot-app/src/assets.rs`: the asset source and the pixel icon table.
- Modify: `crates/saveslot-app/src/main.rs` (use `crate::assets::Assets` instead of `gpui_kit::assets::AllAssets`), `crates/saveslot-app/src/theme.rs` (install the resolver)
- Modify: `crates/saveslot-app/src/ui_tests.rs` (`setup` uses the same asset source)
- Create: `docs/superpowers/plans/pixel-icons-contact-sheet.html` (review aid, removed after the owner approves the icons)
- Modify: `THIRD-PARTY-NOTICES.md`, `CHANGELOG.md`

**Interfaces:**
- Consumes: `theme::is_pixel` (Task 1).
- Produces:
  - `assets::Assets` (unit struct) `impl gpui_kit::AssetSource`. `load("icons/pixel/<name>.svg")` serves from `PIXEL_ICONS`; any other path, and `list`, delegate to `gpui_kit::assets::AllAssets`.
  - `assets::PIXEL_ICONS: &[(&str, &[u8])]`: Lucide file stem → SVG bytes via `include_bytes!`, sorted by stem.
  - `assets::pixel_icon_path(path: &str) -> Option<SharedString>`: `"icons/<stem>.svg"` → `"icons/pixel/<stem>.svg"` when `<stem>` is in `PIXEL_ICONS`, otherwise `"icons/pixel/missing.svg"`. Paths not under `icons/` give `None`.
  - `theme::install_icon_resolver(cx: &mut App)`: calls `gpui_kit::component::set_icon_resolver(cx, |path, cx| if is_pixel(cx) { assets::pixel_icon_path(path) } else { None })`. Called once in `main.rs` after `gpui_kit::init`. `set_dark` already calls `refresh_windows` through `Theme::change`; if not, add it there.

- [ ] **Step 1: Ask the owner** to approve downloading the Pixelarticons release archive (github.com/halfmage/pixelarticons, latest release; state the file name and size from the GitHub API at that moment). Unpack it into a new directory in the scratchpad.

- [ ] **Step 2: Write the failing tests** in `assets.rs`:
  - `every_icon_the_app_and_library_draw_has_a_pixel_icon`:
    - Walk `CARGO_MANIFEST_DIR/src` and `CARGO_MANIFEST_DIR/../../vendor/gpui-component/src` with `std::fs` and collect every `IconName::<Variant>` token.
    - Turn each variant into its Lucide stem by the kebab rule: a hyphen before each capital or digit run that follows a lower-case letter, and before each capital that follows a digit; then lower-case it (`ChevronDown` → `chevron-down`, `Table2` → `table-2`, `Columns3` → `columns-3`).
    - Guard the rule: `gpui_kit::assets::AllAssets.load(&format!("icons/{stem}.svg"))` is `Ok(Some(_))`.
    - Assert each stem is in `PIXEL_ICONS`.
  - `the_table_and_the_folder_agree`: every `assets/icons/pixel/*.svg` except `missing.svg` is in `PIXEL_ICONS` and vice versa, and the table is sorted with no duplicates.
  - `pixel_icon_path_maps_known_unknown_and_foreign_paths`:
    - `"icons/check.svg"` → `Some("icons/pixel/check.svg")`;
    - `"icons/zzz.svg"` → `Some("icons/pixel/missing.svg")`;
    - `"anim/x.png"` → `None`.
  - In `ui_tests` (or `settings_ui_tests.rs`), `switching_to_a_classic_theme_switches_icons_back`: with `AppState` and the resolver installed, `resolve_icon_path("icons/check.svg".into(), cx)` is the pixel path under the pixel dark theme, and the Lucide path after `theme::set_dark` with `dark_theme = "Nord"`.

- [ ] **Step 3: Run them to verify they fail**
  Run: `cargo test -p saveslot-app assets:: switching_to_a_classic_theme`
  Expected: compile error (`assets` module undefined).

- [ ] **Step 4: Make the icons.** For each stem the first test collects:
  - Use the Pixelarticons file of the same name when it exists.
  - Else use the closest relative (the spec lists examples: `circle-check` → a check in a box, `folder-open` → `folder`, `refresh-cw` → `refresh`).
  - Else draw a new one on Pixelarticons' 24-unit grid, in the same stroke weight, as whole-unit rectangles with `shape-rendering="crispEdges"` (the database ones: `table`, `table2`, `columns3`, `rows3`, `key-round`, `sigma`, `funnel`, `layers`, `network`, `workflow`, `waypoints`, `square-function`, `parentheses`, `case-sensitive`, …).
  - Save each one as `assets/icons/pixel/<lucide-stem>.svg`, with `fill="currentColor"` or plain black fill, because GPUI tints the SVG as a mask.
  - `missing.svg` is a plain 2 px outlined square.

- [ ] **Step 5: Implement** `assets.rs` and `install_icon_resolver` per the interfaces. Switch `main.rs` and the test `setup` to `assets::Assets`. Add a *Icons: Pixelarticons* section to `THIRD-PARTY-NOTICES.md`: MIT, © 2019 Gerrit Halfmann, full licence text, and a note that some icons are SaveSlot's own drawings.

- [ ] **Step 6: Run the tests to verify they pass.** Same command; PASS. Then run `cargo test -p saveslot-app` twice; PASS both times.

- [ ] **Step 7: Owner review of the icons.** Generate `pixel-icons-contact-sheet.html`, every pixel icon at 16, 24 and 32 px on both pixel backgrounds, each labelled with its stem. Ask the owner to look and name any to redraw, and redraw those. Delete the contact sheet once approved.

- [ ] **Step 8: Checkpoint.** Add to `CHANGELOG.md`:
  - under *Added*: "The pixel themes use pixel-art icons."
  - under *Internal*: "Icons switch through GPUI Kit's icon resolver; Pixelarticons (MIT) bundled."

  Commit only if the owner asked.

---

### Task 5: Pixel frame on the main screens

**Files:**
- Modify:
  - `crates/saveslot-app/src/op_log.rs` (Recent actions panel labels)
  - `crates/saveslot-app/src/workspace.rs` (`render_tab_strip`)
  - `crates/saveslot-app/src/workspace/status_bar.rs`
  - `crates/saveslot-app/src/app_view.rs` (title-bar environment and read-only badges)
  - `crates/saveslot-app/src/connection_manager/list.rs` (`render_rows`)
  - `crates/saveslot-app/src/grid/cell.rs` (`render_cell`)
  - toolbar buttons with text labels in `query_tab.rs` and `data_tab.rs`
- Test: `crates/saveslot-app/src/ui_tests.rs` (or the screen's own `*_ui_tests.rs`)
- Modify: `CHANGELOG.md`

**Interfaces:**
- Consumes: `border_width`, `notch`, `label_font`, `heading_font`, `is_pixel` (Tasks 1–3).

- [ ] **Step 1: Write the failing wiring test** `the_pixel_theme_reaches_the_tab_strip_and_status_bar`. Open a workspace under the pixel dark theme, with a selected cell in an open table. Assert through the screen's `*_for_test` accessors (add them, ending in `_for_test`, `#[cfg(test)]`) that:
  - the tab strip's border width is 2 px;
  - the status bar's label font is `"Departure Mono"`;
  - the selected cell's outline width is 2 px.

  Under Nord, the same accessors report 1 px, no pixel font, and today's selection style.

- [ ] **Step 2: Run it to verify it fails**
  Run: `cargo test -p saveslot-app the_pixel_theme_reaches`
  Expected: FAIL.

- [ ] **Step 3: Implement**, per spec §Visual language:
  - **Editor tab strip:**
    - bottom border `border_width`;
    - the selected tab is a box on top and sides (`border_width`), filled with the content background, overlapping the strip's bottom border by 2 px, and notched against the chrome colour;
    - unselected tabs have no box and muted text;
    - tab titles (table names) keep the normal font.
  - **Status bar:**
    - its own labels (*Connected*, *Tx: auto*, counts' words) go through `label_font`;
    - durations and numbers also stay in `label_font`, since they are SaveSlot's words;
    - the environment top edge is unchanged.
  - **Title bar:** environment and read-only badges come from `ui::badge` (already pixel). The connection name keeps the normal font.
  - **Connection list (save slots):**
    - each row is a notched box with `border_width` border and a 4 px gap to the next;
    - engine tile on the left, name and host in the normal font, the environment stripe on the left edge as today;
    - the selected row's border is in the primary colour;
    - non-pixel themes render as today.
  - **Grid:** in pixel themes, the selected cell gets a 2 px primary outline instead of today's selection style. Edited values stay in today's pending colour.
  - **Toolbar text buttons** (Run, Format, Review & apply, Refresh, Filter, and the like): label through `label_font` (`Button` implements `Styled`). Icon-only buttons are unchanged.
  - Dialog titles passed as strings: through `label_font` where the dialog takes an element title. Leave the others.
  - **Recent actions panel** (`op_log.rs`): its headers and step labels follow the same rule (SaveSlot's words through `label_font`; statement text and object names in the normal font). Its bars and the gold "slowest" mark are unchanged.

- [ ] **Step 4: Run it to verify it passes.** Same command; PASS. Then `cargo test -p saveslot-app` twice; PASS.

- [ ] **Step 5: Real-window check.** Run the app (`cargo run -p saveslot-app`) with the pixel dark theme, then pixel light, then Nord. Screenshot the connection list, a table with a selected cell, a query tab and an empty tab. Ask the owner to look in their own window. Say plainly what was and wasn't seen.

- [ ] **Step 6: Checkpoint.** Add to `CHANGELOG.md` *Added*: "In the pixel themes, tabs, the status bar, toolbars, the connection list and the selected cell take the pixel look." Commit only if the owner asked.

---

### Task 6: Pixel becomes the default; pastel users move once

**Files:**
- Modify: `crates/saveslot-store/src/settings.rs`
- Modify: `crates/saveslot-app/src/main.rs` (show the notice)
- Modify: existing tests that assume pastel is the default: `theme.rs` tests (`the_built_in_themes_are_pastel_…`, `an_unknown_or_wrong_mode_name_falls_back…`, `changing_the_pastel_hue…`), `settings_ui_tests.rs` (`a_classic_theme_and_the_pastel_hue_apply_from_settings`), and any other hit of `grep -rn "DEFAULT_DARK_THEME\|DEFAULT_LIGHT_THEME" crates`
- Modify: `CHANGELOG.md`

**Interfaces:**
- Consumes: `PIXEL_*_THEME`, `PASTEL_*_THEME` (Task 1).
- Produces:
  - `DEFAULT_LIGHT_THEME = PIXEL_LIGHT_THEME`, `DEFAULT_DARK_THEME = PIXEL_DARK_THEME`.
  - `SETTINGS_VERSION: u32 = 2`.
  - `fn migrate(settings: &mut UserSettings, from_version: u32) -> bool` (private to the store): from version 1, replaces `light_theme == PASTEL_LIGHT_THEME` with `PIXEL_LIGHT_THEME`, and `dark_theme == PASTEL_DARK_THEME` with `PIXEL_DARK_THEME`, each on its own. Returns whether anything changed.
  - `LoadedSettings.moved_to_pixel: bool`.

- [ ] **Step 1: Write the failing store tests** in `settings.rs` tests:
  - `a_version_1_file_on_pastel_moves_both_slots_to_pixel`: write `"version = 1\n[general]\nlight_theme = \"SaveSlot Pastel Light\"\ndark_theme = \"SaveSlot Pastel Dark\"\n"`. Load: both are the pixel names and `moved_to_pixel` is true. The file on disk now has `version = 2` and the pixel names.
  - `only_the_pastel_slot_moves`: v1 with pastel light and `"Nord"` dark gives pixel light and `"Nord"` dark, with `moved_to_pixel` true.
  - `other_themes_are_untouched`: v1 with `"Solarized Light"`/`"Dracula"` loads unchanged, `moved_to_pixel` false, and the file is not rewritten (same modified time).
  - `a_version_2_file_is_not_migrated_again`: v2 with the pastel names keeps the pastel names, and `moved_to_pixel` is false.
  - `a_version_1_file_without_theme_keys_gets_the_new_defaults`: v1 with only `[data]` loads the pixel names (the defaults) with `moved_to_pixel` false, because the user never chose pastel.
  - `the_second_load_after_a_migration_shows_no_notice`: load twice; the second load has `moved_to_pixel` false.

- [ ] **Step 2: Run them to verify they fail**
  Run: `cargo test -p saveslot-store settings`
  Expected: FAIL.

- [ ] **Step 3: Implement**
  - Read the file's `version` before `sanitized()` overwrites it, then call `migrate`.
  - When it returns true, write the migrated settings back with `save_settings`. A failed write is logged and the notice still shows; the next start migrates again, which is safe.
  - Switch the defaults.
  - In `main.rs`, when `loaded_settings.moved_to_pixel`, defer a `Notice::new(Severity::Info, "SaveSlot has a new look", "Your theme moved from SaveSlot Pastel to SaveSlot Pixel. To go back, pick SaveSlot Pastel in Settings → Appearance.")` the way the existing settings notice is shown. Put the strings in `en-US.ftl` if `main.rs`'s other notices use Fluent; otherwise keep the literals as the existing notice does.
  - Update the listed tests to the new defaults. The pastel-hue test resolves `PASTEL_DARK_THEME` explicitly. The built-ins test asserts radius 0 for the defaults and `CONTROL_RADIUS` for the pastel ones.

- [ ] **Step 4: Run all tests to verify they pass**
  Run: `cargo test --workspace` (twice for the app crate).
  Expected: PASS.

- [ ] **Step 5: Checkpoint.** Add to `CHANGELOG.md`:
  - under *Changed*: "SaveSlot Pixel is the new default look. If you used the default SaveSlot Pastel theme, you are moved to SaveSlot Pixel once and told how to switch back; other themes are kept."
  - under *Internal*: "Settings format version 2."

  Commit only if the owner asked.

---

### Task 7: Decision record, user docs, phase doc, final verification

**Files:**
- Create: `docs/decisions/ADR-081-pixel-themes.md`
- Create: `docs/phases/v0.8/phase-15s-pixel-themes.md`
- Modify: `docs/phases/v0.8/phase-15-insight.md` (list 15s), `docs/user/settings.md` (§Themes), `CLAUDE.md` (next free ADR number → ADR-082), `CHANGELOG.md`

- [ ] **Step 1: ADR-081**, in the form of ADR-015 and ADR-032. It covers:
  - the pixel theme family;
  - radius 0 for that family only (amends ADR-032 decision 3; extends ADR-015);
  - 2 px borders and notches on SaveSlot-drawn surfaces only, with library controls keeping 1 px (approach 1; approaches 2 and 3 and why not);
  - the label-font rule (SaveSlot's words vs. user data);
  - Departure Mono at 11/22 px, with the spike's findings;
  - icons through `set_icon_resolver` and the stand-in;
  - the settings v2 migration;
  - licences.

- [ ] **Step 2: User docs.** Add to `docs/user/settings.md` §Themes:
  - the pixel themes are the default;
  - how to go back (pick SaveSlot Pastel or any other theme);
  - the *Regular font for labels* setting;
  - 100 % and 200 % are the sharpest sizes;
  - user theme files cannot be pixel themes.

- [ ] **Step 3: Phase doc** `phase-15s-pixel-themes.md` in the form of `phase-15r-cockroachdb-jobs.md`:
  - parent Phase 15; size M;
  - work items = Tasks 1–6, linking the spec and this plan;
  - not marked complete (CLAUDE.md).

  List it in `phase-15-insight.md`.

- [ ] **Step 4: Final verification**
  Run: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `./scripts/check-deps.sh`, `cargo test --workspace`, then `cargo test -p saveslot-app` again.
  Expected: all clean and passing. Report anything skipped (for example tests whose server variables are unset) and what was not seen in a real window.

- [ ] **Step 5: Checkpoint.** Add to `CHANGELOG.md` *Internal*: "ADR-081 (pixel themes); phase 15s." Confirm `git diff --stat` shows `CHANGELOG.md`. Commit only if the owner asked.
