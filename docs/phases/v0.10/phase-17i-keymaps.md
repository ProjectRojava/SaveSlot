# Phase 17i: Keymaps

| | |
|---|---|
| **Milestone** | v0.10.0 (moved from v0.9, not started there) |
| **Parent** | [Phase 17](../v0.9/phase-17-workspace.md) §17.8 |
| **Depends on** | — |
| **Unblocks** | Phase 18 (action names frozen) |
| **Size** | M |

## Goal

Users coming from DataGrip or VS Code keep their muscle memory: preset keymaps, a searchable settings page, and conflicts found and resolved rather than silently shadowing each other (CU-2).

## Work

- [ ] **Presets** as TOML shipped with the app: SaveSlot default (today's table in `keymap.rs`), IntelliJ/DataGrip-style, VS Code-style. Each maps every SaveSlot action that has an equivalent; the rest keep the default binding.
- [ ] **User overrides** in `keymap.toml` (replacing today's `[keybindings]` table in `settings.toml`, migrated once with the settings version bump).
- [ ] **Keymap settings page:** search by action name or by shortcut (press keys to search), rebind, remove, reset; conflicts shown per key context with a choice of which binding wins.
- [ ] **Stable action names:** the action list is frozen as API for Phase 18; renames go through an alias table so old `keymap.toml` files keep working.

## Tests

- Unit: conflict detection per key context (extends today's conflict test to presets and overrides); alias resolution; settings migration from `[keybindings]`.
- A test that the DataGrip preset maps every action listed as having a DataGrip equivalent (the list is part of the preset).
- UI: search by shortcut, rebind and resolve a conflict.

## Acceptance

Parent criterion 6: the DataGrip-style keymap maps every SaveSlot action that has a DataGrip equivalent; conflicts are detected.

## Docs

`docs/user/customization.md` started: keymaps.
