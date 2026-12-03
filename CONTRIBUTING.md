# Contributing to SaveSlot

## Toolchain

Rust **1.100 or newer** (the GPUI snapshot requires it; see `docs/decisions/ADR-004-msrv-edition-platforms.md`).
`rust-toolchain.toml` selects `stable` with rustfmt and clippy.

## Linux build dependencies (GPUI)

```bash
sudo apt-get install -y build-essential pkg-config libfontconfig-dev libfreetype-dev \
  libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev libx11-xcb-dev libxcb1-dev libxcb-xkb-dev \
  libvulkan-dev libssl-dev libasound2-dev libdbus-1-dev mesa-vulkan-drivers
```

If linking fails with `unable to find library -lxkbcommon-x11`, the `-dev` package (which provides the unversioned
`.so` symlink) is missing. Without root, symlink the runtime library and point the linker at it:

```bash
mkdir -p ~/.local/lib-shim && ln -sf /usr/lib/x86_64-linux-gnu/libxkbcommon-x11.so.0 ~/.local/lib-shim/libxkbcommon-x11.so
export LIBRARY_PATH=~/.local/lib-shim
```

Windows: MSVC toolchain and CMake on `PATH`. macOS 15+: Xcode command line tools.

## Everyday commands

```bash
cargo run -p saveslot-app               # add --verbose for debug logs; SAVESLOT_LOG overrides the filter
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
./scripts/check-deps.sh                 # dependency rules (only saveslot-app may use GPUI)
```

## Test databases

```bash
just db-up && just db-seed && just test-int      # needs docker, psql and `just`
# or by hand:
docker compose -f dev/docker-compose.yml up -d --wait
export SAVESLOT_TEST_PG_URL=postgresql://saveslot:saveslot@localhost:54320/saveslot
export SAVESLOT_TEST_CRDB_URL='postgresql://root@localhost:26258/defaultdb?sslmode=disable'
cargo test -p saveslot-pg
```

Integration tests skip with a message when the URLs are unset. Secure CockroachDB: `dev/certs/README.md`.

## Rules

- Only `saveslot-app` depends on GPUI / GPUI Kit. `saveslot-app` never owns a tokio runtime.
- At most one GPUI Kit upgrade per phase, in its own PR (ADR-002).
- Spikes live under `spikes/` (excluded from the workspace) with outcomes written up in `docs/decisions/spikes.md`.
