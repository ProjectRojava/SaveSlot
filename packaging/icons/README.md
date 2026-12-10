# Icons and logos

The **SVG files are the sources**. Everything else here and in `crates/saveslot-app/assets/` is
rendered from them by `scripts/make-icons.sh` (needs `inkscape` and ImageMagick) and committed, so
building and releasing do not need those tools. After changing an SVG, run the script and commit the
result.

All art is pixel art on a whole-pixel grid (`shape-rendering="crispEdges"`). Do not scale it by a
non-integer factor without re-rendering.

| File | What it is | Used for |
|---|---|---|
| `saveslot-pixel-icon.svg` | 24 px grid, dark rounded tile | The app icon: Linux scalable icon (`.deb`, release archive), and the source of the 128/256/512 px PNGs and the 256 px entry of the `.ico` |
| `saveslot-pixel-favicon.svg` | 16 px grid, simplified | The small sizes: 16/32/48/64 px PNGs and the small `.ico` entries. Also the file to use as a web favicon if SaveSlot gets a site |
| `saveslot-pixel-logo.svg` / `-logo-dark.svg` | Mark and name; dark ink / cream ink | The README (switches with the reader's theme); rendered to `assets/logo*.png` for the welcome screen and *About*, plus `assets/logo-idle*.png` (the same without its cursor) so the welcome screen can blink the cursor (`ui::welcome_logo`) |
| `saveslot-pixel-mark.svg` / `-mark-dark.svg` | The stack alone, transparent; for light / dark backgrounds | Brand use outside the app (slides, social cards, docs) |
| `saveslot-pixel-mark-mono.svg` | The stack in `currentColor` | Single-colour contexts (docs that tint it, print, a macOS template image) |
| `saveslot-pixel-animated-transparent-light-bg.svg` / `-dark-bg.svg` | The stack with a blinking cursor (steps, respects reduced motion), no tile; dark ink for light backgrounds / cream ink for dark | The loading indicator, in the variant that matches the theme: the *Connecting to…* bar, a tab that is still loading, the running-query toolbar (`ui::busy_logo`: two frames, cursor on and off, blinking once a second, in `assets/busy-*.png` at 24 and 48 px). Also for websites and READMEs where motion is welcome |

Generated, do not edit by hand: `saveslot-{16,32,48,64,128,256,512}.png`, `saveslot.ico`, and
`crates/saveslot-app/assets/{logo,logo-dark,logo-idle,logo-idle-dark}.png` and `assets/busy-{light,dark}[-large].png`, `assets/busy-idle-{light,dark}[-large].png`.

Installed names do not follow the source names: the packagers copy `saveslot-pixel-icon.svg` to
`saveslot.svg` because the desktop file asks for `Icon=saveslot`.
