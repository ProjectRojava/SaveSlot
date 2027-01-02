#!/usr/bin/env bash
# Usage: ./run.sh [types|locks|transactions|extensions|rowid|stream]   (all of them without a name)
# Runs offline and with a home folder of its own: a probe tries to download an extension, and must fail.
set -euo pipefail
cd "$(dirname "$0")"
cargo build -q --release
bin=$PWD/target/release
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
mkdir "$work/home"; cd "$work"; export HOME=$work/home
case $(uname) in
  Darwin) offline=(sandbox-exec -p '(version 1)(allow default)(deny network*)') ;;
  *) offline=(unshare -rn) ;;
esac
for probe in ${1:-types locks transactions extensions rowid stream}; do
  echo "== $probe"
  # `stream` reads its memory use from `ps`, which the macOS sandbox refuses. It names no extension.
  if [ "$probe" = stream ]; then "$bin/$probe"; else "${offline[@]}" "$bin/$probe"; fi
done
