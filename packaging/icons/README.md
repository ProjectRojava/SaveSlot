# Icons and logos

The **SVG files are the sources**. The PNG and ICO files here are rendered from them by
`scripts/make-icons.sh` (needs `inkscape` and ImageMagick); the in-app animations in
`crates/saveslot-app/assets/anim/` are baked from the `saveslot-anim-*` files by
`scripts/make-animations.py` (needs Python 3 and Pillow, ADR-057). Both results are committed, so
building and releasing do not need those tools. After changing an SVG, run the script and commit the
result.

All art is pixel art on a whole-pixel grid (`shape-rendering="crispEdges"`). Do not scale it by a
non-integer factor without re-rendering.

| File | What it is | Used for |
|---|---|---|
| `saveslot-pixel-icon.svg` | 24 px grid, dark rounded tile | The app icon: Linux scalable icon (`.deb`, release archive), and the source of the 128/256/512 px PNGs and the 256 px entry of the `.ico` |
| `saveslot-pixel-favicon.svg` | 16 px grid, simplified | The small sizes: 16/32/48/64 px PNGs and the small `.ico` entries. Also the file to use as a web favicon if SaveSlot gets a site |
| `saveslot-pixel-logo.svg` / `-logo-dark.svg` | Mark and name; dark ink / cream ink | Brand use outside the app (slides, social cards, docs) |
| `saveslot-pixel-mark.svg` / `-mark-dark.svg` | The stack alone, transparent; for light / dark backgrounds | Brand use outside the app (slides, social cards, docs) |
| `saveslot-pixel-mark-mono.svg` | The stack in `currentColor` | Single-colour contexts (docs that tint it, print, a macOS template image) |
| `saveslot-pixel-animated-transparent-light-bg.svg` / `-dark-bg.svg` | The stack with a blinking cursor (steps, respects reduced motion), no tile; dark ink for light backgrounds / cream ink for dark | Websites and READMEs where motion is welcome (the app uses `saveslot-anim-loading` instead) |
| `saveslot-anim-<name>-light-bg.svg` / `-dark-bg.svg` / `-auto.svg` | Eight pixel-art animations (CSS `steps()`, respect reduced motion): `splash`, `loading`, `connecting`, `saving`, `saved`, `syncing`, `empty`, `error`. Dark ink for light backgrounds / cream ink for dark / `-auto` follows the reader's colour scheme | The app plays the light-bg and dark-bg files, baked into frame sheets by `scripts/make-animations.py` (`crate::anim`): the splash screen, welcome screen and *About* (splash); views and queries being read (loading); opening and restoring a connection (connecting); applying changes (saving, then saved); background tasks (syncing); empty states and the sidebar's *No matches* (empty); a view or connection that failed (error). The README shows `saveslot-anim-splash-auto.svg` |

Generated, do not edit by hand: `saveslot-{16,32,48,64,128,256,512}.png`, `saveslot.ico`, and
everything in `crates/saveslot-app/assets/anim/` plus `crates/saveslot-app/src/anim/frames.rs`.

Installed names do not follow the source names: the packagers copy `saveslot-pixel-icon.svg` to
`saveslot.svg` because the desktop file asks for `Icon=saveslot`.
