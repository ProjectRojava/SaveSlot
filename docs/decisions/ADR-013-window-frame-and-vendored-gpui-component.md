# ADR-013: App-drawn window frame, and a vendored gpui-component without the shadow margin

- **Status:** Accepted.

## Context
GNOME on Wayland does not offer server-side decorations, so GPUI falls back to client-side decorations and the window had no title bar or window controls at all.
SaveSlot now renders gpui-component's `TitleBar` (minimise, maximise, close, drag, double-click to maximise) at the top of `AppView`, with `TitleBar::window_options()` as the base of the window options.

gpui-component's `Root` wraps every window in `window_border()`, which on Linux reserves a fixed 20px margin around the frame for a drop shadow and does not let the app change it (`Root` hard-codes `window_border()`; the size is a private const).
On the maintainer's machine (GNOME 50, Wayland, AMD RADV/Vulkan) that margin showed as a solid white band, with or without `WindowBackgroundAppearance::Transparent`.
`WAYLAND_DEBUG` showed the app doing everything the compositor needs for a transparent margin (ARGB8888 dmabufs, no opaque region, `set_window_geometry(20, 20, …)` excluding the margin), so the white comes from the app's own rendering. We could not capture the window's pixels to find out where it comes from.

## Decision
Vendor gpui-component 0.12.0 under `vendor/gpui-component` and use it through `[patch.crates-io]` in the workspace `Cargo.toml`.
The changes, each marked with a `SaveSlot patch (ADR-013)` comment (Apache-2.0 requires modified files to say so):

- `src/window_border.rs`: `SHADOW_SIZE = 0` on every platform.
- `src/kbd.rs` (2026-12-26, with keymaps): a hint shows every step of a shortcut such as `Ctrl+K Ctrl+S`, not only the first, and `Kbd::text` is public for our tests.
- `src/dialog/alert_dialog.rs` (2026-12-26): Cancel and OK of a question sit in a key context, `AlertDialogButtons`. The library binds Enter to OK in the whole dialog, so Enter deleted or discarded while Cancel had the focus. Our keymap gives Enter back to the focused button there. Enter in a text field of a question still means OK.

The window is opaque again (default `window_background`): with no margin, transparency is not needed, and an opaque window keeps subpixel text antialiasing.

## Consequences
- No shadow around the window on Linux; the 1px frame border stays. Resizing uses the 4px band inside the frame edge.
- `gpui-kit` stays pinned `=0.12.0`; upgrading it means re-applying these patches to the matching gpui-component version or dropping the patch.
- `vendor/` is excluded from the workspace, so clippy and the workspace tests do not run on it. `cargo deny` accepts it (path dependency).

## Revisit when
Upstream makes the shadow size configurable on `Root`, or the white margin is explained and fixed upstream. Then delete `vendor/` and the `[patch]` section, if upstream also shows every step of a shortcut and lets Enter press the focused button of a question.
