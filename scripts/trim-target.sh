#!/usr/bin/env bash
# Keeps Cargo's target folder under a size limit; Cargo has no setting for this.
# Over the limit it drops the incremental caches first, then runs `cargo clean`
# (the next build is then a full one).
# Limit in GB: SAVESLOT_TARGET_LIMIT_GB (default 40).
set -euo pipefail
cd "$(dirname "$0")/.."

limit_gb="${SAVESLOT_TARGET_LIMIT_GB:-40}"
if ! [[ "$limit_gb" =~ ^[0-9]+$ ]]; then
    echo "SAVESLOT_TARGET_LIMIT_GB must be a whole number of GB, got '$limit_gb'" >&2
    exit 1
fi
target="${CARGO_TARGET_DIR:-target}"
[[ -d "$target" ]] || exit 0

size_kb() { du -sk "$target" | cut -f1; }
over_limit() { (($(size_kb) > limit_gb * 1024 * 1024)); }
report() { echo "$target: $(($(size_kb) / 1024 / 1024)) GB (limit $limit_gb GB)"; }

report
over_limit || exit 0
# Deleting under a running compiler breaks that build.
if pgrep -x rustc >/dev/null; then
    echo "a compiler is running, so nothing was removed" >&2
    exit 0
fi
find "$target" -type d -name incremental -prune -exec rm -rf {} +
if over_limit; then
    cargo clean
fi
[[ -d "$target" ]] && report
exit 0
