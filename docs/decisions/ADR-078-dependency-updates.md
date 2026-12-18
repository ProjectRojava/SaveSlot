# ADR-078: Dependency updates

Status: accepted

## Context

Until now only GPUI Kit had an upgrade rule (ADR-002). Other crates changed only as a side effect of feature work, and `cargo deny` ran only on PRs, so an advisory published against an unchanged `Cargo.lock` went unnoticed until the next PR. Several crates are pinned exactly (`=`) for stated reasons: `rowan` (ADR-022), the Parquet/Arrow family, `rust_xlsxwriter`, `calamine`, `chardetng`, `encoding_rs`, `minijinja` (ADR-050). `gpui-component` is vendored with a patch (ADR-013).

## Decisions

1. **Advisories are checked weekly** by the `Advisories` workflow (`cargo deny check advisories` on a schedule, also runnable by hand), on top of the full `cargo deny check` on every PR. A failing run is fixed first: update the crate, or, when no fixed release exists, add an `ignore` entry with a reason to `deny.toml` and revisit it at every lockfile refresh.
2. **Lockfile refresh once per phase, at its start**: `cargo update` (semver-compatible versions only) in its own commit or PR, never mixed with feature work, so a regression can be told apart from a feature bug. Resolver 3 prefers versions that build on the declared `rust-version`, so a refresh does not raise the MSRV by accident.
3. **Breaking-version bumps** of caret dependencies (`rusqlite`, `tokio-postgres`, `rustls`, `zstd`, `toml_edit`, `keyring`, …) **once per release** (v0.9, v0.10, …), one crate or family per PR. `rusqlite` (it bundles SQLite, so SQLite's security fixes arrive through it) and the `rustls` stack are taken as soon as a security fix needs them, without waiting for a release.
4. **Exact pins move only on need**: a fix, a feature or an advisory, with the release notes read. The Parquet/Arrow crates move together. Lifting or changing a pin's reason updates the ADR that set it.
5. **GPUI Kit** keeps ADR-002's rule (at most one upgrade per phase, own PR). An upgrade also re-applies or drops the vendored `gpui-component` patch (ADR-013), re-measures the MSRV (ADR-004), checks whether the `chrono` advisory ignore in `deny.toml` can go, and is looked at in a real window: UI tests prove wiring, not rendering or input.
6. **Toolchain**: `rust-toolchain.toml` tracks stable. The MSRV is raised only when a dependency needs it, and ADR-004 records the new floor and why.
7. **Every update PR** runs fmt, clippy (`-D warnings`), the full test suite with the PostgreSQL, CockroachDB and SQLite servers (async and UI suites twice), `cargo deny check` and `./scripts/check-deps.sh`; driver or TLS bumps also run the nightly slow tests. It reviews the `Cargo.lock` diff for crates that were not there before, regenerates `THIRD-PARTY-NOTICES.md` (`python3 scripts/gen-notices.py`) and adds an `### Internal` line to `CHANGELOG.md`.

## Consequences

- New advisories surface within a week without anyone opening a PR. GitHub notifies about a failed scheduled run only the person who last changed the workflow's schedule, so whoever owns dependency hygiene should be that person.
- Cargo crates are updated by hand on this rhythm rather than by a bot opening one PR per crate.
- GitHub Actions versions (`actions/checkout`, `cargo-deny-action`, …) are not covered here; they are bumped by hand when touched.
