#!/usr/bin/env bash
# Build a release archive for the current platform: dist/saveslot-<version>-<os>-<arch>.{tar.gz,zip}
# plus a .sha256 next to it. Used by the release workflow; runnable by hand.
#
#   scripts/package.sh                 # builds with --locked --release
#   TARGET=aarch64-apple-darwin scripts/package.sh   # cross-target (the target must be installed)
#
# macOS also produces SaveSlot.app (unsigned; see docs/user/install.md for the Gatekeeper steps).
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION=$(cargo metadata --no-deps --format-version 1 | python3 -c \
  'import json,sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"]=="saveslot-app"))')
TARGET=${TARGET:-}
case "$(uname -s)" in
  Linux) OS=linux ;;
  Darwin) OS=macos ;;
  MINGW*|MSYS*|CYGWIN*) OS=windows ;;
  *) echo "unsupported OS $(uname -s)" >&2; exit 1 ;;
esac
ARCH=$(uname -m); [ "$ARCH" = arm64 ] && ARCH=aarch64; [ "$ARCH" = amd64 ] && ARCH=x86_64
EXE=saveslot; [ "$OS" = windows ] && EXE=saveslot.exe

if [ -n "$TARGET" ]; then
  cargo build --locked --release -p saveslot-app --target "$TARGET"
  BIN="target/$TARGET/release/$EXE"
  case "$TARGET" in aarch64-*) ARCH=aarch64 ;; x86_64-*) ARCH=x86_64 ;; esac
else
  cargo build --locked --release -p saveslot-app
  BIN="target/release/$EXE"
fi

NAME="saveslot-$VERSION-$OS-$ARCH"
OUT="dist/$NAME"
rm -rf "$OUT"; mkdir -p "$OUT" dist
cp "$BIN" "$OUT/"
cp LICENSE README.md CHANGELOG.md THIRD-PARTY-NOTICES.md "$OUT/"
mkdir -p "$OUT/icons"; cp packaging/icons/saveslot*.png "$OUT/icons/"
# The icon theme looks it up by the desktop file's `Icon=saveslot`, whatever the source is called.
cp packaging/icons/saveslot-pixel-icon.svg "$OUT/icons/saveslot.svg"
[ "$OS" = windows ] && cp packaging/icons/saveslot.ico "$OUT/icons/"
[ "$OS" = linux ] && cp packaging/linux/saveslot.desktop "$OUT/"

if [ "$OS" = macos ]; then
  APP="$OUT/SaveSlot.app/Contents"
  mkdir -p "$APP/MacOS" "$APP/Resources"
  cp "$BIN" "$APP/MacOS/saveslot"
  sed -e "s/@VERSION@/$VERSION/" -e "s/@SHORT_VERSION@/${VERSION%%-*}/" \
    packaging/macos/Info.plist > "$APP/Info.plist"
  ICONSET=$(mktemp -d)/saveslot.iconset; mkdir -p "$ICONSET"
  for s in 16 32 128 256 512; do
    cp "packaging/icons/saveslot-$s.png" "$ICONSET/icon_${s}x${s}.png"
  done
  cp packaging/icons/saveslot-32.png "$ICONSET/icon_16x16@2x.png"
  cp packaging/icons/saveslot-64.png "$ICONSET/icon_32x32@2x.png"
  cp packaging/icons/saveslot-256.png "$ICONSET/icon_128x128@2x.png"
  cp packaging/icons/saveslot-512.png "$ICONSET/icon_256x256@2x.png"
  iconutil -c icns "$ICONSET" -o "$APP/Resources/saveslot.icns"
  # The linker signs only the executable. Without a signature over the whole bundle the signature
  # is invalid, and macOS calls a downloaded app "damaged". Ad-hoc: no certificate needed. Last,
  # because any later change to the bundle breaks the seal.
  codesign --force --sign - "$OUT/SaveSlot.app"
  codesign --verify --deep --strict "$OUT/SaveSlot.app"
fi

cd dist
if [ "$OS" = windows ]; then
  ARCHIVE="$NAME.zip"; rm -f "$ARCHIVE"; (cd "$NAME" && 7z a -tzip "../$ARCHIVE" . >/dev/null)
else
  ARCHIVE="$NAME.tar.gz"; tar -czf "$ARCHIVE" "$NAME"
fi
if command -v sha256sum >/dev/null; then sha256sum "$ARCHIVE" > "$ARCHIVE.sha256"; else shasum -a 256 "$ARCHIVE" > "$ARCHIVE.sha256"; fi
echo "built dist/$ARCHIVE"; cat "$ARCHIVE.sha256"
