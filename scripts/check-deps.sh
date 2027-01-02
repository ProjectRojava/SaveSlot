#!/usr/bin/env bash
# Enforce the dependency rules from Phase 0 (design §5.1, §6.2):
#  1. Only saveslot-app may depend on GPUI / GPUI Kit.
#  2. saveslot-app may use tokio::sync channel types but must not own a tokio runtime.
#  3. The UI branches on engine capabilities, never on the engine kind (ADR-017).
set -euo pipefail
cd "$(dirname "$0")/.."
fail=0

for toml in crates/saveslot-core/Cargo.toml crates/saveslot-pg/Cargo.toml crates/saveslot-sqlite/Cargo.toml crates/saveslot-duckdb/Cargo.toml crates/saveslot-mysql/Cargo.toml crates/saveslot-model/Cargo.toml crates/saveslot-store/Cargo.toml crates/saveslot-net/Cargo.toml crates/saveslot-conformance/Cargo.toml crates/saveslot-sql/Cargo.toml crates/saveslot-lang/Cargo.toml crates/saveslot-transfer/Cargo.toml crates/saveslot-schema/Cargo.toml crates/saveslot-diagram/Cargo.toml; do
  [ -f "$toml" ] || continue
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

# saveslot-transfer awaits SessionHandle futures and runs file I/O on its own threads (ADR-049): it
# must not depend on tokio or tokio-postgres directly, so it can never start or need a runtime.
if [ -f crates/saveslot-transfer/Cargo.toml ] && grep -Eq '^\s*tokio(-postgres)?\s*(=|\.)' crates/saveslot-transfer/Cargo.toml; then
  echo "ERROR: saveslot-transfer must not depend on tokio runtime crates directly (ADR-049)"; fail=1
fi

# The DuckDB engine is synchronous and runs on the session's own thread (ADR-109 §2).
if [ -f crates/saveslot-duckdb/Cargo.toml ] && grep -Eq '^\s*tokio(-postgres)?\s*(=|\.)' crates/saveslot-duckdb/Cargo.toml; then
  echo "ERROR: saveslot-duckdb must not depend on tokio (ADR-109)"; fail=1
fi

# One crypto backend for rustls (`ring`, ADR-005). With a second one built in, rustls cannot choose
# between them, and a library that leaves the choice to it panics on its first TLS connection.
if grep -q '^name = "aws-lc-rs"' Cargo.lock; then
  echo "ERROR: aws-lc-rs is in Cargo.lock; rustls must have ring alone (cargo tree -i aws-lc-rs)"; fail=1
fi

# Engine kinds are profile data in the connection form (and its error hints) and in tests; any
# other UI code asks `Capabilities` (or the dialect), so a new engine needs no UI branches.
allowed='crates/saveslot-app/src/((form_model|connection_form|connect)|[a-z_]*_tests)\.rs'
if grep -rEn 'EngineKind::|ServerFlavor::' crates/saveslot-app/src | grep -Ev "^($allowed):"; then
  echo "ERROR: saveslot-app branches on the engine kind; use Capabilities (ADR-017)"; fail=1
fi

# Dependency tree check (authoritative): no gpui crate reachable from the non-UI crates.
for c in saveslot-core saveslot-model saveslot-pg saveslot-sqlite saveslot-duckdb saveslot-mysql saveslot-store saveslot-sql saveslot-lang saveslot-transfer saveslot-schema saveslot-diagram; do
  [ -d "crates/$c" ] || continue
  if cargo tree -p "$c" --prefix none -e normal 2>/dev/null | grep -Eiq '^(gpui|gpui-)'; then
    echo "ERROR: $c transitively depends on GPUI"; fail=1
  fi
done
exit $fail
