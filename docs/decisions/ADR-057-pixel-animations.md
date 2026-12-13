# ADR-057: The pixel-art animations are baked into frame sheets and played by a per-element timer

- **Status:** Accepted (v0.6).

## Context

`packaging/icons/` holds eight animated pixel-art SVGs: `splash`, `loading`, `connecting`, `saving`, `saved`, `syncing`, `empty` and `error`. Each comes for light backgrounds, for dark backgrounds, and as `-auto`, which follows the viewer's colour scheme. They animate with CSS `@keyframes`, every one with `steps(1)`, and respect `prefers-reduced-motion`.

GPUI cannot play them:

- Its SVG renderer (`usvg`) ignores CSS animations, and the `-auto` files' `var()` colours.
- GPUI's own SVG animation only rotates or fades a single-colour icon.

The app's earlier blinking logo was two PNG frames swapped by `with_animation`. That requests a new frame on every display refresh while visible, so the view holding it re-renders about 60 times a second, for a picture that changes twice a second.

## Decision

1. **Bake, do not render at run time.** `scripts/make-animations.py` (Python 3 and Pillow) reads the light-bg and dark-bg files. It works out the moments at which any keyframe changes and draws the picture at each moment. Because of `steps(1)`, the picture changes only at those moments. Consecutive identical pictures are merged. The art is whole-pixel rectangles, so the script draws it exactly, with no SVG renderer.
   - The script writes one sheet of distinct frames per animation, theme and display scale to `crates/saveslot-app/assets/anim/`. Each sheet is drawn at twice its display scale for high-density screens.
   - It writes each animation's timeline to `src/anim/frames.rs`, a generated file.
   - The results are committed, so building needs neither the script nor Pillow.
   - It replaces the busy and welcome logo PNGs that `make-icons.sh` used to render.
2. **Timelines.** A timeline is an intro played once, then a loop.
   - The splash has an intro (the name spelled out, 1.9 s), then a 6 s loop: its 1.2 s slots and 1 s prompt line up every 6 s.
   - **saved** and **error** play once and then hold their still frame. A success should not keep repeating, and an error panel that keeps shaking is hard to read.
3. **Playback redraws only when the picture changes.** `anim::art(id, Art, scale)` shows one frame of a sheet by clipping it.
   - A small player entity, kept with `window.use_keyed_state`, sleeps until the next change and then notifies.
   - GPUI redraws the views that contain a notified view, so each frame change costs one render of the containing views. That is a few per second at most, against every display refresh before.
   - A play-once animation stops its timer when it ends. The player is dropped when its element is no longer drawn.
4. **Reduce motion.** A new setting, *Reduce motion* (off by default), sets GPUI's `App::reduce_motion`. With it on:
   - every animation shows its still frame (the SVG's own reduced-motion picture), and no timer runs;
   - the startup splash is skipped.
   GPUI does not read the operating system's preference, so this is SaveSlot's own setting.
5. **Where each animation is used.**
   - **splash:** the startup splash screen, the welcome screen and *About*.
   - **loading:** loading views and a running query.
   - **connecting:** *Connecting to…* and reconnecting after a lost connection.
   - **saving / saved:** applying changes, in tables and in result edits.
   - **syncing:** running background tasks, on the status bar and in the Background Tasks window.
   - **empty:** empty states and the sidebar's *No matches*.
   - **error:** a view that failed to load, and a failed connection.

   Animations are not used in lists, tree rows or grid cells, where many would move at once.
6. **The splash screen** is the first screen when the *Splash screen* setting is on (the default). It plays the intro and then shows the connections by itself, about 5 s after start (amended from 2.5 s). It names the author above the version. Any key or click skips it. Startup work runs before the window opens, so the splash adds no waiting of its own beyond those 5 s. It does not hide a slow start.

## Consequences

- About 85 KB of frame sheets are embedded in the binary.
- Changing an animation means editing its SVG and re-running the script. The script stops with an error on CSS it does not handle: timings other than `steps(1)`, transforms other than translations, or paths that are not whole-pixel rectangles.
- The `-auto` files are not used in the app. The README shows `saveslot-anim-splash-auto.svg`, where a browser plays it.
- Sizes are whole multiples of the art (1×, 2×, 4× and 6× for the splash), so the pixels stay crisp. Other sizes fall back to the nearest baked scale, which blurs.
