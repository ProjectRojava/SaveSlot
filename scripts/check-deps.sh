#!/usr/bin/env bash
# Enforce the dependency rules from Phase 0 (design §5.1, §6.2):
#  1. Only saveslot-app may depend on GPUI / GPUI Kit.
#  2. saveslot-app may use tokio::sync channel types but must not own a tokio runtime.
set -euo pipefail
cd "$(dirname "$0")/.."
fail=0

for toml in crates/saveslot-core/Cargo.toml crates/saveslot-pg/Cargo.toml crates/saveslot-store/Cargo.toml crates/saveslot-net/Cargo.toml; do
  if grep -Eiq '^\s*(gpui|gpui-kit|gpui-component|gpui-pre|gpui_)' "$toml"; then
    echo "ERROR: $toml depends on GPUI (only saveslot-app may)"; fail=1
  fi
done

if grep -rEn 'tokio::(runtime|spawn|main)|#\[tokio::' crates/saveslot-app/src; then
  echo "ERROR: saveslot-app must not use the tokio runtime (use saveslot-pg::DriverRuntime)"; fail=1
fi
if grep -Eq '^\s*tokio(-postgres)?\s*(=|\.)' crates/saveslot-app/Cargo.toml; then
  echo "ERROR: saveslot-app must not depend on tokio runtime crates directly"; fail=1
fi

# Dependency tree check (authoritative): no gpui crate reachable from the non-UI crates.
for c in saveslot-core saveslot-pg saveslot-store; do
  if cargo tree -p "$c" --prefix none -e normal 2>/dev/null | grep -Eiq '^(gpui|gpui-)'; then
    echo "ERROR: $c transitively depends on GPUI"; fail=1
  fi
done
exit $fail
