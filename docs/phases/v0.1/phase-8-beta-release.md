# Phase 8: Beta Hardening and v0.1.0-beta Release

| | |
|---|---|
| **Depends on** | Phases 0–7 |
| **Unblocks** | Public beta, feedback loop toward v0.1.0 |
| **Size** | M |
| **Design refs** | [§4.1 Supported versions](../../design.md#41-supported-versions), [§15 Testing](../../design.md#15-testing-strategy), [§16 Packaging](../../design.md#16-packaging-and-release) |

## Goal

Freeze features. Verify SaveSlot against the full supported PostgreSQL and CockroachDB version matrix on all three operating systems. Package installable builds, write the user documentation, and publish **v0.1.0-beta.1** on GitHub Releases with honest release notes and an easy path for users to report problems.

## In scope

- Feature freeze and bug triage
- Final version matrix + CI coverage
- End-to-end manual test plan on Linux, macOS, and Windows
- Release engineering: versioning, packaging, release CI, checksums
- User docs, README, CONTRIBUTING, issue templates
- Beta feedback process and the v0.1.0 (non-beta) exit criteria

## Out of scope

- New features (anything new goes to `post-0.1`)
- Code signing/notarization (documented as a known limitation; tracked for v0.2)
- Auto-update

## Work breakdown

### 8.1 Feature freeze and triage

- [ ] Declare the freeze on `main`. From here, only bug fixes, docs, and release tooling are allowed.
- [ ] Triage all open issues into `beta-blocker`, `beta-nice-to-have`, and `post-0.1`.
- [ ] Beta blocker definition: data loss or an unintended write, a crash on a common path, a connection failure for a supported configuration, incorrect values displayed, or a security issue (secret leakage, TLS downgrade).

### 8.2 Version matrix (finalize design §4.1)

- [ ] Pin the exact versions tested, e.g. PostgreSQL 15, 16, 17, 18 (+ 19 if released) and CockroachDB *N-1* and *N* majors. Record them in the README and release notes.
- [ ] CI integration matrix runs the full driver suite on every version on every PR to `main` (Linux). Nightly: the full matrix + the slow tests (1M-row paging, 10M export, contention retries).
- [ ] One-off manual verification against **managed services**: CockroachDB Cloud (Basic/Standard, `verify-full`, cluster routing options) and at least one managed Postgres (e.g. RDS / Cloud SQL / Neon / Supabase). Document the configuration notes discovered (e.g. connection-poolers like PgBouncer in transaction mode break session-level `SET`s and cursors; document this or detect it).

### 8.3 End-to-end test plan

- [ ] `docs/testing/beta-test-plan.md`: a checklist of the W1–W6 workflows (design §3) + every phase's acceptance criteria, condensed.
- [ ] Run it on Linux (X11 and Wayland; at least one Intel/AMD iGPU and one NVIDIA machine, since GPUI needs Vulkan), macOS 15+ (Apple Silicon, plus Intel if a universal build ships), and Windows 10 and 11, against PG and CRDB. Record the results in `docs/testing/beta-results-<version>.md`.
- [ ] **Platform floor check:** confirm the documented minimums (macOS 15+, Windows 10+, Linux with Vulkan) and what users see below them (a clear error rather than a crash, if possible). Test a Linux VM / remote desktop without GPU passthrough and document the result.
- [ ] **Data safety drills:** concurrent edits, ambiguous commit (kill the server mid-apply), read-only profiles, a production-tag confirmation, and quitting with pending changes and open transactions.
- [ ] **Soak test:** leave the app connected for 8 h with periodic queries, then check memory growth and session liveness. Also run sleep/resume of the laptop and network drop/reconnect.
- [ ] **Security review:** grep logs, config, history, and crash files for secrets after a full test run. Check that TLS mode `verify-full` cannot silently downgrade. Run `cargo audit` / `cargo deny` with no unaddressed advisories, and do a license check (all deps compatible with AGPL-3.0; GPUI's large dependency tree makes this worth automating with `cargo deny check licenses`). Confirm the bundled Lucide icon license (ISC) is credited in the About dialog / `THIRD-PARTY-NOTICES`.

### 8.4 Release engineering

- [ ] Versioning: set `version = "0.1.0-beta.1"` in `[workspace.package]`. Embed the git hash + build date at build time (`build.rs` or `vergen`) for the About dialog and logs.
- [ ] Set up `cargo-dist` (or a hand-written workflow) triggered on tag `v*`, producing:
  - Linux: `x86_64` + `aarch64` `.tar.gz`. `.deb` via `cargo-deb` with runtime dependencies declared (Vulkan loader, xkbcommon, fontconfig, Wayland/X11 libs). AppImage optional.
  - macOS: universal binary in an `.app` bundle zipped (or `.dmg`), with `LSMinimumSystemVersion` set to 15.0. Unsigned, with the Gatekeeper workaround documented (`xattr -d com.apple.quarantine`, or right-click → Open).
  - Windows: `.zip` + `.msi`. Unsigned, with the SmartScreen notice documented.
- [ ] App metadata: icon (all sizes), a `.desktop` file for Linux, `Info.plist` for macOS, and a Windows resource file (icon + version info).
- [ ] SHA-256 checksums for every artifact, attached to the release.
- [ ] A release workflow dry-run on a `v0.1.0-beta.0-rc` tag in a fork or a draft release before the real tag.
- [ ] Reproducibility basics: `Cargo.lock` committed (it already is), `--locked` builds, and a pinned toolchain.

### 8.5 Documentation

- [ ] **README.md:** what SaveSlot is, screenshots/GIF, a feature list, the supported DB versions and OSes, install instructions per OS, a quick start, known limitations, the license, and links.
- [ ] **User docs** in `docs/user/`: connections (incl. CockroachDB Cloud TLS walkthrough), browsing data, SQL editor & history, editing data & safety model, export, settings & config file locations, keyboard shortcuts, and troubleshooting (keychain, TLS errors, poolers).
- [ ] **CONTRIBUTING.md:** dev setup (Rust ≥ the MSRV from ADR-004; GPUI's per-OS build deps: Xcode CLT on macOS, MSVC + CMake on Windows, the Linux package list), `dev/docker-compose.yml`, the GPUI Kit upgrade policy (ADR-002), running unit/integration tests, architecture overview (link to `design.md`), coding conventions, and the ADR process.
- [ ] **CHANGELOG.md** (Keep a Changelog) with the 0.1.0-beta.1 entry.
- [ ] `SECURITY.md`: how to report vulnerabilities privately.
- [ ] Update `design.md` to reflect the as-built decisions (ADRs, deviations), and mark it "v0.1 as built".

### 8.6 Community and feedback loop

- [ ] GitHub issue templates: bug report (asks for OS, SaveSlot version, DB flavor/version, logs) and feature request. Add a PR template.
- [ ] Help → "Report a bug" opens the issue page with the version and OS prefilled (**no** logs or connection data are auto-attached; the user attaches them manually).
- [ ] Labels: `beta-blocker`, `post-0.1`, `db:postgres`, `db:cockroach`, `area:*`.
- [ ] Beta cadence: `beta.N` releases every ~2 weeks for fixes.

### 8.7 v0.1.0 (stable) exit criteria (defined now, evaluated after beta)

- [ ] No open `beta-blocker` issues for 2 consecutive beta releases.
- [ ] No reported data-safety issue (unintended writes or lost edits) open.
- [ ] The test plan is fully green on the latest beta across all OSes and the DB matrix.
- [ ] Docs reviewed by at least one person who didn't write them.

## Acceptance criteria

1. Tag `v0.1.0-beta.1` → the release workflow publishes artifacts for Linux (x86_64, aarch64), macOS, and Windows, with checksums and release notes, and with no manual steps beyond writing the notes.
2. A fresh machine per OS installs from the release artifact alone, following the README, and completes the W1–W6 workflows against PG and CRDB.
3. The full CI matrix is green. `cargo audit` and `cargo deny` are clean or have documented exceptions.
4. The secret-leak audit finds no passwords in any file SaveSlot writes.
5. README, user docs, CONTRIBUTING, CHANGELOG, and SECURITY are published, and the known limitations are listed in the release notes.

## Known limitations to state in the release notes (expected)

- Unsigned binaries (Gatekeeper/SmartScreen warnings).
- OFFSET-based paging: deep pages on very large tables are slow.
- No editing of query results, no import, and no schema editing.
- No SSH tunnels.
- Connection poolers in transaction mode (PgBouncer) are not supported.
- PG tables without a primary key / NOT NULL unique key are read-only.
- DDL reconstruction for PostgreSQL omits triggers, policies, grants, and storage parameters.
- Platform floor: macOS 15+, Windows 10+, and Linux with a working Vulkan driver (some VMs and remote desktops won't work).
- Screen reader support goes through AccessKit and varies by platform. State the tested status per platform from Phase 7.

## Definition of done

`v0.1.0-beta.1` is published on GitHub Releases, the announcement is posted wherever the maintainers choose, and the beta feedback board is open.
