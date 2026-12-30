# Phase 21a: v0.11: signed builds and disk image

| | |
|---|---|
| **Status** | Draft (2026-12-29) |
| **Milestone** | v0.11.0 |
| **Depends on** | Phase 18 (v0.10 released); an Apple Developer Program membership (21a.2) and a Windows signing service (21a.3), both in the owner's name |
| **Unblocks** | Automatic updates, package managers and a preview channel ([phase 21.1](phase-21-carry-over-and-release.md#211-carry-over-from-v010)) |
| **Size** | M, not counting the wait for accounts and approvals |
| **Roadmap refs** | [§11 Release engineering](../../roadmap.md#11-release-engineering-and-distribution) (§11.2) |
| **Feature IDs** | None new |

## Goal

A person who downloads SaveSlot can tell that it comes from this project, and macOS and Windows open it without calling it unknown. macOS gets a disk image. Linux downloads can be checked against the workflow run that built them.

The three platforms do not wait for each other: each ships signed as soon as its own part is done.

## Where things stand

- Every build is unsigned. The macOS app has an ad-hoc signature, so that macOS does not call it damaged.
- `scripts/package.sh` makes an unsigned disk image for one processor at a time, and `release.yml` uploads it. An Apple silicon image was built and checked by hand on 2026-12-29; CI has not run it, and no Intel image was built.
- The repository holds no certificates and no signing secrets.
- On 2026-12-29 the `macos-x86_64` release build was cancelled twice without ever getting a `macos-15` runner.

## In scope

- macOS: Developer ID signature, hardened runtime, notarization, disk image
- Windows: Authenticode signature, installer, signed portable zip
- Linux: signed provenance for every download
- The release workflow, the release notes and the pages that say the builds are unsigned

## Out of scope

- Automatic updates, package managers, `.rpm`, AppImage, Flatpak (phase 21.1)
- The Mac App Store and the Microsoft Store
- Signing again the files of releases already published

## Only the owner can do

Each needs an identity, a payment or a secret. Keys and passwords are added to GitHub by the owner and are never pasted into an issue, a commit or a chat.

- [ ] Join the Apple Developer Program (99 USD a year). Create a *Developer ID Application* certificate and an App Store Connect API team key.
- [ ] Apply to SignPath Foundation, or buy a certificate (21a.1).
- [ ] Create the GitHub environment `release`, limited to `v*` tags, and add the secrets to it.

## Work breakdown

### 21a.1 Decisions and spikes

- [ ] **Windows signing service.** [SignPath Foundation](https://signpath.org/terms.html) is free for open source, but accepts projects case by case, asks for a published code signing policy and multi-factor login, and signs in its own name. Azure Artifact Signing [takes individuals only from some countries](https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart). A bought certificate keeps its key on hardware, so CI needs the seller's cloud signing. Apply to SignPath first.
- [ ] **One disk image or two.** The roadmap asks for a universal binary (one download for every Mac); `package.sh` makes one image per processor. Proposal: universal disk image, built by one job, and keep the two `.tar.gz` files.
- [ ] **Linux signature.** [GitHub build attestations](https://github.com/marketplace/actions/attest-build-provenance) need no key, and are checked with `gh attestation verify`. A GPG signature over `SHA256SUMS` works without `gh`, but the owner has to keep a key. Proposal: attestations; add GPG if a package manager asks for it.
- [ ] **ADR: signing.** What is signed and by whom, where the secrets live, what a release does when signing fails, how a key is replaced.

### 21a.2 macOS

- [ ] Sign the app with the Developer ID certificate, hardened runtime and a secure timestamp. Start without entitlements; add one only for a feature that fails without it.
- [ ] Notarize the app and staple the ticket to it, then pack the `.tar.gz` and the disk image from the stapled app.
- [ ] Sign, notarize and staple the disk image. Checksums are written after stapling.
- [ ] Without the certificate, `package.sh` still makes an ad-hoc signed build, for local use and dry runs.
- [ ] Move the Intel build off the `macos-15` queue: a universal build, or `macos-15-intel`.
- [ ] Try every feature that reaches outside the app in the signed build: keychain, external tools, `pg_dump` and `psql`, password source commands, proxies, file dialogs.
- [ ] Check what the keychain asks when a signed build replaces an ad-hoc one, and say so in the release notes if people will see a prompt.

### 21a.3 Windows

- [ ] Sign `saveslot.exe`, and `saveslot-lsp.exe` if Phase 20 ships it.
- [ ] Installer (MSI) built from the signed programs, then signed itself. It installs, upgrades and uninstalls, and leaves settings and connections in place.
- [ ] Portable zip with the signed programs.
- [ ] If each release needs approval by hand, the workflow waits long enough for it and fails clearly when none comes.

### 21a.4 Linux

- [ ] Attest every release file, `SHA256SUMS` included, in the job that made it.
- [ ] `docs/user/install.md` shows how to check a download.

### 21a.5 Release workflow and docs

- [ ] Signing runs only in the `release` environment. Pull requests and dry runs build unsigned and say so.
- [ ] A tag build fails if a platform that is set to be signed comes out unsigned. No release goes out half signed without the notes saying which half.
- [ ] After signing, the workflow checks the result: `codesign --verify`, `spctl --assess`, `stapler validate` on macOS; `signtool verify /pa` on Windows; `gh attestation verify` for Linux.
- [ ] Third-party actions that see a secret or a build are pinned to a commit.
- [ ] Update what says "unsigned": the release notes text in `release.yml`, `README.md`, `SECURITY.md`, `docs/user/install.md`.

## Acceptance criteria

1. On a Mac that never had SaveSlot, the downloaded disk image and `.tar.gz` open with no **Open Anyway** step, on Apple silicon and Intel, also without a network connection at first start.
2. On Windows, the installer and the portable program show a verified publisher. SmartScreen may still warn while the certificate is new; the install page says so if it does.
3. `gh attestation verify` passes for every Linux download and fails for a changed file.
4. No secret appears in a log or an artifact, and a pull request from a fork cannot reach one.
5. Installing over v0.10 keeps connections, settings, history and saved passwords.

## Testing

- A dry run of the release workflow builds every package without secrets.
- A pre-release tag (`0.11.0-rc.K`) signs and notarizes for real before the release does.
- Criteria 1, 2 and 5 are tried by hand on real machines; the results file names the machines, and what was not tried.

## Risks

- **Apple enrollment does not go through** (some applicants in some countries report this): macOS ships unsigned, and Windows and Linux do not wait.
- **SignPath declines or is slow**: apply early; the fallback is a bought certificate.
- **Notarization is slow or refuses a build**: the release candidate finds it before the release does.
- **A certificate expires or leaks**: the ADR says how to replace it. Timestamps keep signed builds valid after expiry.

## Definition of done

Acceptance criteria green for each platform that ships signed; the ADR accepted; the install page and README say what is signed; the items of phase 21.1 that this covers are ticked, or moved on with a reason.
