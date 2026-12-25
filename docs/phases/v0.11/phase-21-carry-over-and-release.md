# Phase 21: v0.11 part 3: carry-over, field fixes and release

| | |
|---|---|
| **Status** | Draft. Fill in 21.1 at v0.10 feature freeze |
| **Milestone** | v0.11.0 |
| **Depends on** | Phase 18 (v0.10 released); Phases 19 and 20 for the release steps |
| **Unblocks** | — |
| **Size** | M (depends on what slips out of v0.10) |
| **Roadmap refs** | [§11 Release engineering](../../roadmap.md#11-release-engineering-and-distribution), [§11.4 Stability promises](../../roadmap.md#114-stability-promises-from-v010), [§14.1 v0.11 sketch](../../roadmap.md#141-v011-reach-sketch) |
| **Feature IDs** | Carry-over IDs from v0.10 (21.1); none new |

## Goal

Finish what v0.10 left at freeze, fix what users report after the first stable-promise release, and ship v0.11.0 with DuckDB and the language server without breaking anything v0.10 promised.

## In scope

- Work that moved out of v0.10 at feature freeze
- Fixes for problems users report on v0.10 (held capacity)
- Release of v0.11.0: quality gates, packaging for the new engine and the new binary, docs

## Out of scope

- New features beyond Phases 19 and 20. Requests that arrive as field reports go to the v0.12 list.
- The WASM plugin API (CU-8): it waits for extension requests that the declarative extension points cannot meet (roadmap §14.1).

## Work breakdown

### 21.1 Carry-over from v0.10

Filled in at v0.10 freeze from Phase 18's `later` label. Known candidates today:

- [ ] DBG-1: the PL/pgSQL debugger, if it did not make v0.10 (Phase 17l, slippable by design).
- [ ] CU-5 external tools and CU-6 settings export/import, if they moved out of v0.10 (Phase 17k, may slip).
- [ ] Pageant support for SSH agents on Windows, if `russh` still lacks it (Phase 9 risks).
- [ ] Features disabled behind a setting during the v0.10 RC cycle (Phase 18 risks): fix and turn back on, or remove.

Each item keeps the acceptance criteria from its original phase.

### 21.2 Field fixes

- [ ] Triage: label `0.11-field` for reports against v0.10; a blocker is defined as in Phase 18. Without telemetry, reports are the only signal, so the issue templates ask for the engine, server version, platform and a redacted log.
- [ ] Hold about a third of v0.11's capacity for these fixes. Expected areas: managed-cloud quirks (RDS/Aurora, Cloud SQL, Azure, Neon, Supabase), very large catalogs, platform-specific rendering and keychain problems.
- [ ] Every fix gets a regression test in the suite that matches it (conformance, UI wiring or unit), and a `Fixed` changelog line.

### 21.3 Stability promises

- [ ] The v0.10 compatibility fixtures (Phase 18.6) load unchanged.
- [ ] A new engine kind in `connections.toml` and workspace files is additive. v0.10 reads a file with a DuckDB profile, skips that profile with a message that names the version needed, and keeps the others.
- [ ] New action names (open data file, DuckDB-specific actions) are additions only; no action is renamed.

### 21.4 Release

- [ ] Compatibility matrix gains DuckDB on all three platforms and the `saveslot-lsp` protocol tests.
- [ ] Packages ship the `saveslot-lsp` binary next to `saveslot` (macOS, Windows, Linux formats from Phase 18.4); auto-update replaces both.
- [ ] Publish the Zed and VS Code extensions from Phase 20.5, with the owner's go-ahead for each registry.
- [ ] Release candidates as in Phase 18.1, shortened: `0.11.0-rc.K` until one RC has no new blockers.
- [ ] Benchmark suite within budgets, now including DuckDB and LSP completion.
- [ ] Docs site gains the DuckDB and language server pages; release notes list what moved in from v0.10.

## Acceptance criteria

1. Every 21.1 item that is in v0.11 meets its original phase's acceptance criteria.
2. Zero open `release-blocker` and no open `0.11-field` issue labelled as a blocker.
3. v0.10 compatibility fixtures pass; v0.10 opens a v0.11 `connections.toml` that holds a DuckDB profile and keeps working.
4. Auto-update from 0.10.x to 0.11.0 works on all platforms and installs `saveslot-lsp`.

## Risks

- **A large carry-over** squeezes Phases 19 and 20. Decide at freeze: if carry-over and field fixes need more than half of v0.11, the language server moves to v0.12, since DuckDB has more users waiting on it.
- **Field reports cluster on one engine or platform**: the held capacity goes there first, even if it delays an extension registry release.

## Definition of done

`v0.11.0` tagged and published on all channels; changelog complete; roadmap §14.1 marked shipped with a pointer to the v0.12 plan.
