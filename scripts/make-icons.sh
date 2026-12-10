#!/usr/bin/env bash
# Regenerates every raster icon from the SVG sources in packaging/icons/ (see its README.md).
# Needs inkscape and ImageMagick (`magick`). The results are committed, so building or releasing
# SaveSlot does not need either tool; run this only after changing an SVG.
set -euo pipefail
cd "$(dirname "$0")/.."

ICONS=packaging/icons
UI=crates/saveslot-app/assets
mkdir -p "$UI"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# Pixel art must stay crisp: render with a whole number of device pixels per art pixel.
render() { # svg width out
  inkscape --export-type=png --export-width="$2" --export-filename="$3" "$1" >/dev/null 2>&1
}

# Operating-system icons. The 16-pixel-grid favicon is drawn for small sizes and scales by whole
# multiples to 16/32/48/64. The 24-pixel-grid icon has more detail and is used from 128 up: it is
# drawn at 1536 px (64 px per art pixel), then reduced.
for s in 16 32 48 64; do
  render "$ICONS/saveslot-pixel-favicon.svg" "$s" "$ICONS/saveslot-$s.png"
done
render "$ICONS/saveslot-pixel-icon.svg" 1536 "$tmp/icon-1536.png"
for s in 128 256 512; do
  magick "$tmp/icon-1536.png" -filter Lanczos -resize "${s}x${s}" "$ICONS/saveslot-$s.png"
done
# Windows: 16/32/48 from the favicon, 256 from the icon.
magick "$ICONS/saveslot-16.png" "$ICONS/saveslot-32.png" "$ICONS/saveslot-48.png" \
  "$ICONS/saveslot-256.png" "$ICONS/saveslot.ico"

# In-app logo (About dialog, welcome screen), shown at half their file size so they stay sharp on
# high-density screens. Light-theme and dark-theme variants.
render "$ICONS/saveslot-pixel-logo.svg" 432 "$UI/logo.png"
render "$ICONS/saveslot-pixel-logo-dark.svg" 432 "$UI/logo-dark.png"
# The welcome screen blinks the logo's cursor (`ui::welcome_logo`) with the same two-frame trick as
# the loading logo below: this frame is the logo without its cursor (the orange path that starts at
# x = 2). The logo SVGs carry no class to strip by, and editing them would break their signature.
for v in "" -dark; do
  sed -E 's#<path fill="\#FF6B3D" d="M2 9h1v1h-1z[^"]*"/>##' "$ICONS/saveslot-pixel-logo$v.svg" \
    > "$tmp/logo-idle$v.svg"
  grep -q 'd="M2 9h1v1h-1z' "$tmp/logo-idle$v.svg" && { echo "could not strip the logo cursor" >&2; exit 1; }
  render "$tmp/logo-idle$v.svg" 432 "$UI/logo-idle$v.png"
done

# The blinking logo of the loading states, one per theme (cream ink for dark backgrounds, dark ink
# for light ones): GPUI cannot play an SVG animation, so the blink is two frames, with the cursor
# (the `.c` path of the animated SVG) and without it. Two sizes, each shown at half its file size:
# 24 px (toolbars, bars) and 48 px (a whole tab loading).
for theme in light dark; do
  svg="$ICONS/saveslot-pixel-animated-transparent-$theme-bg.svg"
  sed -E 's#<path class="c"[^>]*>##' "$svg" > "$tmp/idle-$theme.svg"
  render "$svg" 48 "$UI/busy-$theme.png"
  render "$tmp/idle-$theme.svg" 48 "$UI/busy-idle-$theme.png"
  render "$svg" 96 "$UI/busy-$theme-large.png"
  render "$tmp/idle-$theme.svg" 96 "$UI/busy-idle-$theme-large.png"
done
echo "icons regenerated"
