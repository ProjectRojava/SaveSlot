# ADR-004: MSRV, edition, platform floor

- **Status:** Accepted (Phase 0)

## Decision

- **Edition 2024** everywhere (`[workspace.package] edition = "2024"`).
- **MSRV: Rust 1.100** (`rust-version = "1.100"`). Measured, not guessed: building `gpui-pre-macros 0.3.15` on 1.99.1
  fails with `E0658: use of unstable library feature trim_prefix_suffix`; it builds on **1.100.1**. (GPUI Kit's docs
  quoted 1.92+, which is out of date for this snapshot.) `rust-toolchain.toml` tracks `stable`.
- **Resolver 3**, workspace lints (`unsafe_code = "forbid"`, `clippy::all = "warn"`).
- **Platform floor** (from GPUI): macOS 15+, Windows 10+, Linux with Wayland or X11 **and Vulkan**.

## Platform verification status

| Platform | Status |
|---|---|
| Ubuntu (Wayland session), debug build | Built and launched; window opens (Wayland client-side decorations fallback). Tests pass |
| Linux X11 / no-GPU Vulkan (lavapipe) | **Not verified.** `libvulkan_lvp` is installed on the dev machine, but no GPU-less run was done |
| macOS 15, Windows 11 | **Not verified** (no access to those OSes in the Phase 0 environment). CI (`ci.yml`) builds and tests all three; the first CI run is the verification |

S9 therefore remains open until the first green CI run on macOS and Windows and a manual run on each.
