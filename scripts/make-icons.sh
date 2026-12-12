#!/usr/bin/env bash
# Regenerates every raster icon from the SVG sources in packaging/icons/ (see its README.md).
# Needs inkscape and ImageMagick (`magick`). The results are committed, so building or releasing
# SaveSlot does not need either tool; run this only after changing an SVG.
set -euo pipefail
cd "$(dirname "$0")/.."

ICONS=packaging/icons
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

# The in-app animations (loading, splash and the others) are baked from the animated SVGs by
# scripts/make-animations.py (ADR-057).
echo "icons regenerated"
