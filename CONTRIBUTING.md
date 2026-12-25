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

A seeded PostgreSQL image with realistic data, for manual and automated testing, is described in [dev/seed](dev/seed/README.md).

Integration tests skip with a message when the URLs are unset. Secure CockroachDB: `dev/certs/README.md`.

## Architecture in one minute

Four crates: `saveslot-core` (pure model, SQL generation, edit planning, export writers; no I/O), `saveslot-pg` (driver: tokio runtime, session actors), `saveslot-store` (config files, keychain, history, export files) and `saveslot-app` (GPUI UI; the only crate that may use GPUI). `docs/design.md` has the full picture, `docs/decisions/` the reasons behind the non-obvious choices, and `CLAUDE.md` the coding, Rust, architecture, naming and safety rules the codebase follows (they apply to human contributors too).

## Checks before a PR

```bash
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace            # with PostgreSQL and CockroachDB up (see above)
./scripts/check-deps.sh
cargo deny check                  # licenses, advisories, sources (cargo install cargo-deny)
```

Anything that touches the database must pass on **both** PostgreSQL and CockroachDB. Slow measurements (10M-row export) run weekly in CI and by hand: `cargo test -p saveslot-pg --test export_perf -- --ignored --nocapture`.

## Architecture decisions (ADRs)

A decision that is not obvious from the code (protocols, SQL strategy, safety trade-offs, dependencies) gets a short `docs/decisions/ADR-NNN-topic.md`: context, decision, consequences, known limits. Take the next free number.

## Releases

1. Update `version` in the root `Cargo.toml` and add a `## [x.y.z]` section to `CHANGELOG.md`. It becomes the release notes, without its `### Internal` part.
2. Regenerate notices if dependencies changed: `python3 scripts/gen-notices.py`.
3. Tag `vX.Y.Z[-pre]` and push the tag. The `Release` workflow builds every platform and creates a **draft** GitHub release with `SHA256SUMS`; read it, then publish. To rehearse, run the workflow manually (dry run builds artifacts only).
4. `scripts/package.sh` builds the archive for the current platform by hand.

Labels are listed in `.github/labels.yml` (`scripts/create-labels.sh` applies them). SaveSlot is in beta for the whole 0.x series (ADR-046), so new features are as welcome as fixes, docs and tooling.

## Rules

- Only `saveslot-app` depends on GPUI / GPUI Kit. `saveslot-app` never owns a tokio runtime.
- At most one GPUI Kit upgrade per phase, in its own PR (ADR-002).
- Dependency updates follow ADR-078: `cargo update` once at the start of each phase in its own PR, breaking-version bumps once per release, exact pins only when needed; advisories are checked weekly in CI.
- Spikes live under `spikes/` (excluded from the workspace) with outcomes written up in `docs/decisions/spikes.md`.
