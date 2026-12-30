# Phase 21: v0.11 part 3: carry-over, field fixes and release

| | |
|---|---|
| **Status** | Draft. 21.1 filled in at the v0.10 freeze (2026-12-27) |
| **Milestone** | v0.11.0 |
| **Depends on** | Phase 18 (v0.10 released); Phases 19 and 20 for the release steps |
| **Unblocks** | — |
| **Size** | M (depends on what slips out of v0.10) |
| **Roadmap refs** | [§11 Release engineering](../../roadmap.md#11-release-engineering-and-distribution), [§11.4 Stability promises](../../roadmap.md#114-stability-promises-from-v010), [§14.1 v0.11 sketch](../../roadmap.md#141-v011-reach-sketch) |
| **Feature IDs** | Carry-over IDs from v0.10 (21.1); none new |

## Goal

Make CSV imports faster, finish what v0.10 left at freeze, fix what users report after the first stable-promise release, and ship v0.11.0 with DuckDB and the language server without breaking anything v0.10 promised.

## In scope

- **Priority: faster CSV imports** ([21.5](#215-faster-csv-imports-priority)), the first work after v0.10
- Load more rows of a query result ([21.6](#216-load-more-rows-of-a-query-result))
- Work that moved out of v0.10 at feature freeze
- Fixes for problems users report on v0.10 (held capacity)
- Release of v0.11.0: quality gates, packaging for the new engine and the new binary, docs

## Out of scope

- New features beyond Phases 19 and 20 and load more rows (21.6). Requests that arrive as field reports go to the v0.12 list.
- The WASM plugin API (CU-8): it waits for extension requests that the declarative extension points cannot meet (roadmap §14.1).

## Work breakdown

21.5 comes first: the owner made it a priority on 2026-12-28.

### 21.1 Carry-over from v0.10

From [phase 18](../v0.10/phase-18-release.md#moved-to-later), at the v0.10 freeze. 17f–17l are all in v0.10. Signing comes first, because the others build on it.

- [ ] Signed builds on macOS, Windows and Linux, with a disk image for macOS and an installer for Windows: planned in [phase 21a](phase-21a-signed-builds.md).
- [ ] Automatic updates, after signing.
- [ ] Homebrew, winget, Flathub, AUR, `.rpm`, AppImage; a preview channel.
- [ ] A website: a landing page with a table to try, the downloads, and the user docs built with mdBook ([design](../../superpowers/specs/2026-12-28-website-design.md), [build plan](../../superpowers/plans/2026-12-28-website.md)). It waits for nothing else here and can go live before v0.11.0.
- [ ] Two identical builds in CI, and a list of parts (SBOM) for each release.
- [ ] Audits with NVDA and Orca; performance numbers from Windows and Linux machines.
- [ ] `aws-lc-rs` instead of `ring` as the crypto backend of `rustls`, which deprecated `ring` (ADR-005).
- [ ] Pageant support for SSH agents on Windows, with SSH tunnels (v0.12).
- [ ] Features disabled behind a setting during the v0.10 RC cycle: fix and turn back on, or remove.

Each item keeps the acceptance criteria from its original phase.

### 21.2 Field fixes

- [ ] Triage: label `0.11-field` for reports against v0.10; a blocker is defined as in Phase 18. Without telemetry, reports are the only signal, so the issue templates ask for the engine, server version, platform and a redacted log.
- [ ] Hold about a third of v0.11's capacity for these fixes. Expected areas: managed-cloud quirks (RDS/Aurora, Cloud SQL, Azure, Neon, Supabase), very large catalogs, platform-specific rendering and keychain problems.
- [ ] Every fix gets a regression test in the suite that matches it (conformance, UI wiring or unit), and a `Fixed` changelog line.

### 21.3 Stability promises

- [ ] The v0.10 compatibility fixtures (Phase 18.2) load unchanged.
- [ ] A new engine kind in `connections.toml` and workspace files is additive. In a workspace, v0.10 leaves the DuckDB data source out, says so by name and keeps the others. In `connections.toml` it does not skip: SaveSlot stops and names the version needed (ADR-096). So a `connections.toml` that holds a DuckDB profile is written in a newer format, with `needs = "0.11.0"`; in the current format v0.10 would take it for a damaged file and set it aside.
- [ ] New action names (open data file, DuckDB-specific actions) are additions only; no action is renamed.

### 21.4 Release

- [ ] Compatibility matrix gains DuckDB on all three platforms and the `saveslot-lsp` protocol tests.
- [ ] Packages ship the `saveslot-lsp` binary next to `saveslot` in every format v0.10 ships in.
- [ ] Publish the Zed and VS Code extensions from Phase 20.5, with the owner's go-ahead for each registry.
- [ ] Release candidates as in Phase 18.7: `0.11.0-rc.K` until one RC has no new blockers.
- [ ] Benchmark suite within budgets, now including DuckDB and LSP completion.
- [ ] The user pages gain the DuckDB and language server pages; release notes list what moved in from v0.10.

### 21.5 Faster CSV imports (priority)

Where v0.10 stands ([numbers](../../perf/v0.10.md#the-budget-that-changed)): 10 million rows into PostgreSQL take 6.5 s and 4.3 s of processor time; `psql \copy` takes 2.6 s and about 0.1 s. The budget is three times as long as `psql`.

- [ ] Find out where the time goes with `import_perf` and a profiler: reading, converting, writing the `COPY` text, waiting for the server. Every batch of 5,000 rows is a savepoint, a `COPY` and a release, sent one after the other.
- [ ] Try, and keep only what the measurement proves: larger batches; preparing the next batch while the server loads the last; fewer round trips; passing values on without copying them.
- [ ] Measure the other engines too, and a server with network delay, where each round trip costs more.
- [ ] Agree on a new budget with the owner once the first numbers are in, and write it into roadmap §9. Proposal: at most 1.5 times as long as `psql \copy`.
- [ ] Nothing is lost for it: a bad row is still named by row and line, a refused batch is still undone on its own (ADR-049), **Cancel** still works, and memory stays constant.

### 21.6 Load more rows of a query result

A console result that stops at the row limit gets a **Load more** button: the statement runs again with a higher limit, up to 100,000 rows, without page numbers or infinite scroll. The [design](../../superpowers/specs/2026-12-29-load-more-results-design.md) holds the rules and the [build plan](../../superpowers/plans/2026-12-29-load-more-results.md) the tasks. It needs no driver changes.

- [ ] Limits, and replacing a result's rows in the grid (plan task 1).
- [ ] Loading more rows, only for statements that read, with edits, cancel and failures handled as designed (plan task 2).
- [ ] Footer, user docs and ADR (plan task 3).

## Acceptance criteria

1. Every 21.1 item that is in v0.11 meets its original phase's acceptance criteria.
2. Zero open `release-blocker` and no open `0.11-field` issue labelled as a blocker.
3. v0.10 compatibility fixtures pass. Given a v0.11 `connections.toml` that holds a DuckDB profile, v0.10 changes nothing and says that SaveSlot 0.11.0 is needed. A workspace with a DuckDB data source still opens in v0.10, which leaves that source out by name and keeps the others.
4. Installing 0.11.0 over 0.10.x keeps connections and settings and installs `saveslot-lsp`, on all platforms. v0.10 has no updater, so this is a manual install; if automatic updates (21.1) ship in 0.11.0, it updates itself to a newer test build on all platforms.
5. CSV imports meet the budget agreed in 21.5, and the import tests pass unchanged on every engine.
6. A cut-off console result loads more rows as the [design](../../superpowers/specs/2026-12-29-load-more-results-design.md) describes, on every engine, DuckDB included.

## Risks

- **A large carry-over** squeezes Phases 19 and 20. Decide at freeze: if carry-over and field fixes need more than half of v0.11, the language server moves to v0.12, since DuckDB has more users waiting on it.
- **Field reports cluster on one engine or platform**: the held capacity goes there first, even if it delays an extension registry release.

## Definition of done

`v0.11.0` tagged and published on all channels; changelog complete; roadmap §14.1 marked shipped with a pointer to the v0.12 plan.
