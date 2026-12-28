# Phase 17j: Themes

| | |
|---|---|
| **Milestone** | v0.10.0 (moved from v0.9, not started there) |
| **Parent** | [Phase 17](../v0.9/phase-17-workspace.md) §17.8 |
| **Depends on** | Phase 15s (pixel themes, ADR-081) |
| **Unblocks** | — |
| **Size** | S |

Design: [Themes](../../superpowers/specs/2026-12-26-themes-design.md). Build plan: [Themes](../../superpowers/plans/2026-12-26-themes.md). Decision: [ADR-103](../../decisions/ADR-103-own-sql-colours-live-themes-and-high-contrast.md).

## Goal

Finish what users need to make SaveSlot look like home, on top of the theme work that already exists (CU-3).

## Starting point

Already there (`saveslot-app::theme`, 15s): built-in pastel, pixel and classic themes; user theme files (GPUI Kit theme JSON) in the themes folder through SaveSlot's own catalogue (ADR-014), with `reload_catalog`; a user file cannot claim a pixel name; `ThemeChoice::System` follows the OS appearance at start-up.

## Work

- [x] **High-contrast** built-in theme (light and dark), checked by the existing contrast test at a higher ratio.
- [x] **Live reload** of the themes folder: a changed or new file is picked up without a restart (watcher shared with 17c where a workspace is open, its own otherwise); a broken file is reported by name and the last good version stays in use.
- [x] **Follow OS appearance while running:** switching the OS between light and dark switches the theme when the choice is System (if GPUI reports the change; otherwise a documented limitation).
- [x] **Editor colour scheme overrides** per SQL token kind (keywords, identifiers, strings, numbers, comments, parameters, errors), independent of the UI theme, in settings.

## Tests

- Unit: token colour overrides merge onto a theme; contrast of the high-contrast themes.
- UI: a theme file edited on disk applies without restart; a broken file keeps the previous theme and shows the notice.

## Acceptance

High-contrast themes ship; editing a user theme file applies live; token colours can be overridden.

## Docs

`docs/user/settings.md` §Themes and `docs/user/customization.md`: user themes, live reload, token colours.

## Checked at the v0.10 freeze (2026-12-27)

Contrast: `saveslot-app/src/theme/palette.rs`. Live reload, following the system and own SQL colours: `saveslot-app/src/theme_ui_tests.rs`. Acceptance met. Following the system was tested with a simulated change only.
