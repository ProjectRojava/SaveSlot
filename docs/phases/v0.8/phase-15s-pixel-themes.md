# Phase 15s: Pixel themes

| | |
|---|---|
| **Parent** | [Phase 15](phase-15-insight.md) |
| **Depends on** | — |
| **Unblocks** | — |
| **Size** | M |

## Goal

Two built-in themes, *SaveSlot Pixel Dark* and *SaveSlot Pixel Light*, with square controls, 2 px chrome borders, stepped notches, pixel icons and Departure Mono labels become the default, while every other theme keeps today's look. Design: [pixel theme design](../../superpowers/specs/2026-12-17-pixel-theme-design.md). Plan: [pixel themes plan](../../superpowers/plans/2026-12-17-pixel-themes.md). Decision: [ADR-081](../../decisions/ADR-081-pixel-themes.md).

## Work

- [ ] **1. Palettes and `is_pixel`:** the two pixel palettes (radius 0), `theme::is_pixel`, catalogue entries, contrast test, a user file cannot claim a pixel name.
- [ ] **2. Pixel font and label setting:** bundle Departure Mono, `label_font` / `heading_font`, the *Regular font for labels* setting.
- [ ] **3. Shared builders:** 2 px borders, notches and pixel labels in the `ui.rs` builders; `badge_on` with the real backdrop.
- [ ] **4. Pixel icons:** Pixelarticons and SaveSlot's own drawings, the icon resolver, `assets::Assets`, run-time switching test, the contact sheet.
- [ ] **5. Screens:** tab strip, status bar, connection list, selected-cell cursor and toolbars take the pixel frame.
- [ ] **6. Defaults and migration:** pixel themes become the defaults; settings v1 to v2 migration with a one-time notice.
- [ ] **7. Docs:** ADR-081, `docs/user/settings.md`, this phase doc, final verification.

## Tests

- Unit: palette contrast (4.5:1 for text roles), pixel-name detection, label-font truth table, settings migration (both slots, mixed, untouched, already v2, a v1 file without theme keys, no file after an earlier SaveSlot, a fresh install).
- UI: radius, icons and label font switch between a pixel and a non-pixel theme at run time; every icon in use has a pixel drawing; bordered corner squares are painted over the border; the strip-tab underline stays 2 px in other themes; data in the status bar and the Recent actions popover keeps the UI font.

## Acceptance

Both pixel themes are the default for new and pastel-default users, every other theme renders as before, and switching theme at run time needs no restart.

## Docs

`docs/user/settings.md` §Themes; ADR-081.

## Status

Not complete. Work items 1 to 7 are built on the `pixel-themes` branch; the owner looked at it in a real window on 2026-12-18 and said it looks good.
