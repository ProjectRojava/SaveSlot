# Phase 18: v0.10 "Release": hardening and launch

| | |
|---|---|
| **Milestone** | v0.10.0 |
| **Depends on** | Phases 9–17, including [17f–17l](#before-the-freeze-phase-17f17l), which moved here from v0.9 |
| **Unblocks** | — |
| **Size** | M, plus 17f–17l |
| **Roadmap refs** | [§9 Performance budgets](../../roadmap.md#9-performance-budgets-for-v010), [§10 Quality](../../roadmap.md#10-quality-and-testing-strategy), [§11 Release engineering](../../roadmap.md#11-release-engineering-and-distribution), [§12 Milestones](../../roadmap.md#12-milestones) |
| **Feature IDs** | SC-11, RUN-9, CN-15, CU-2, CU-3, CU-5, CU-6 and DBG-1, through 17f–17l; none after the freeze |

## Goal

Ship v0.10.0: every milestone's acceptance criteria green on the full compatibility matrix, performance budgets met, signed and auto-updating builds on every platform, documentation complete, and the stability promises frozen (SaveSlot stays at 0.x, ADR-046).

## In scope

- The part of Phase 17 that v0.9 did not start: 17f–17l, finished before the freeze
- Feature freeze and release-candidate cycle
- Performance budget sign-off; soak tests; accessibility audit
- Security review and supply-chain checks
- Signing, notarization, auto-update, package managers, release channels
- Docs site; migration guides
- Stability promise freeze (formats, action names, extractor API, CLI flags)

## Out of scope

- New features beyond 17f–17l. Anything not merged at freeze moves to a later milestone (including DBG-1 if unfinished).

## Work breakdown

### Before the freeze: Phase 17f–17l

Each has its own checklist, tests and acceptance criteria; together they finish [Phase 17](../v0.9/phase-17-workspace.md).

| Subphase | Scope | Size | What the freeze (18.6) needs from it |
|---|---|---|---|
| [17f](phase-17f-ddl-data-sources.md) | DDL folder data sources (SC-11) | M | the new data source kind in `connections.toml` and `workspace.toml` |
| [17g](phase-17g-run-configurations.md) | Run configurations (RUN-9) | M | `run.toml` |
| [17h](phase-17h-import-from-other-tools.md) | Import from DBeaver, DataGrip and Beekeeper Studio (CN-15) | M | — (the migration guides in 18.5 use it) |
| [17i](phase-17i-keymaps.md) | Keymap presets, `keymap.toml`, settings page (CU-2) | M | `keymap.toml`, the action names and their alias table |
| [17j](phase-17j-themes.md) | High-contrast themes, live reload, OS appearance, token colours (CU-3) | S | the token colour settings |
| [17k](phase-17k-external-tools-and-settings-export.md) | External tools, settings export and import (CU-5, CU-6); may slip | M | the external tool settings and the settings archive |
| [17l](phase-17l-plpgsql-debugger.md) | Recording and replaying PL/pgSQL runs (DBG-1) | L | the shortcut names of the recording tab |

### 18.1 Freeze and RC cycle

- [ ] Declare feature freeze once 17f–17k are merged or moved out; create `release/0.10` branch; only fixes merge there (cherry-picked from `main`).
- [ ] Triage labels: `release-blocker`, `0.10-fix`, `later`. Blocker definition: data loss or silent wrong data, security issue, crash in a core workflow, guard-rail/read-only bypass, budget miss > 10%, accessibility blocker in a core workflow.
- [ ] `0.10.0-rc.K` every time the blocker list empties; two consecutive RCs with no new blockers → `0.10.0`.

### 18.2 Quality gates

- [ ] Full compatibility matrix green (roadmap §10): PG supported majors, CRDB two majors, SQLite, MySQL 8.0/8.4/latest, MariaDB LTS, plus the scheduled managed-service job (RDS, Cloud SQL, Azure).
- [ ] Re-run every phase's acceptance criteria (Phases 0–17) as a scripted checklist; record results in `docs/release/0.10-checklist.md`.
- [ ] Benchmark suite on reference hardware (one Linux, one macOS, one Windows machine, specs recorded) against all budgets in roadmap §9 and design §14.
- [ ] 8-hour soak per OS: memory, file handles, sessions, GPU memory flat (within 5%).
- [ ] Fuzzers: ≥ 7 CPU-days cumulative since the last parser change with no open crash.
- [ ] Accessibility audit: keyboard-only walkthrough of W1–W6 plus explorer, schema compare, import wizard; screen reader pass (VoiceOver, NVDA, Orca) on the same flows; contrast check of all built-in themes.
- [ ] Upgrade testing: configs and `saveslot.db` from every 0.x release migrate cleanly; downgrade refuses with a clear message instead of corrupting.

### 18.3 Security

- [ ] Internal review against roadmap §8 and design §12: secret handling paths, SSH host-key logic, guard rails, read-only layers, template sandbox, external tool and dump/restore argument handling, update verification.
- [ ] `cargo-deny` (advisories, licenses compatible with AGPL-3.0, bans), `cargo-audit`; SBOM (CycloneDX) generated per release.
- [ ] `SECURITY.md` with reporting process; signing keys documented (who holds them, rotation plan).

### 18.4 Signing, packaging, updates

- [ ] macOS: Developer ID signing, hardened runtime, notarization, stapling; universal binary; DMG.
- [ ] Windows: Authenticode signing (decision from roadmap V8 made by v0.9); MSI and portable ZIP.
- [ ] Linux: tarball, `.deb`, `.rpm`, AppImage, Flatpak manifest submitted to Flathub.
- [ ] Package managers: Homebrew cask, winget manifest, AUR package (community-maintained welcome; SaveSlot provides the PKGBUILD).
- [ ] Auto-update: signed manifest (Ed25519, offline key) listing versions, channels, and artifact hashes; app verifies manifest signature and artifact hash before install; asks the user; disabled for package-manager installs (detected by install path/marker).
- [ ] Channels: Stable and Preview (nightly) with separate config dirs.
- [ ] Reproducible builds: documented build environment; CI verifies two independent builds produce identical Linux binaries (best effort for macOS/Windows).

### 18.5 Documentation

- [ ] mdBook docs site published from `docs/user/`: getting started per engine, feature guides by roadmap §7 area, keyboard reference generated from the keymap, inspection reference generated from metadata, extractor template reference, security model, FAQ, troubleshooting (GPU/Vulkan requirements, keychain issues, SSH).
- [ ] Migration guides: coming from DataGrip, DBeaver, pgAdmin (concept mapping, keymap choice, importing data sources).
- [ ] `CHANGELOG.md` complete since 0.1; release notes with supported matrix and known limitations.

### 18.6 Stability promises (roadmap §11.4)

- [ ] Freeze and document: config/workspace file schemas (with JSON Schema files for editor support), action names, extractor template context, CLI flags.
- [ ] Add compatibility tests that load fixture files from v0.10 and must keep passing in every later version.

## Acceptance criteria

1. Zero open `release-blocker` issues; two consecutive RCs without new blockers.
2. Every phase acceptance checklist green on the full matrix; budgets met on all three reference machines.
3. Signed/notarized artifacts install without security warnings on macOS and Windows; auto-update from `0.10.0-rc.N` to `0.10.0` works on all platforms.
4. Docs site live with every section in §18.5.
5. Stability compatibility tests in CI.

## Risks

- **Late blockers in big subsystems** (language engine, diff engine): the RC cycle allows multiple rounds; features may be disabled behind a setting rather than delaying v0.10 if the blocker is isolated and the feature is not a core workflow.
- **Signing logistics** (certificates, Apple account): start procurement now; the repository has no signing credentials yet.

## Definition of done

`v0.10.0` tagged and published on all channels; roadmap marked "Shipped" with a pointer to the next plan; the roadmap's later horizon (§14) turned into the next design document.
