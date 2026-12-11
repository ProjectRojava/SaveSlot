# ADR-046: SaveSlot stays at 0.x; a 1.0 happens only when the owner decides

- **Status:** Accepted. Replaces the 1.0.0 target in the roadmap (§11.1) and Phase 18.

## Context

The roadmap planned milestones v0.2–v0.9 and then a v1.0.0 release with frozen stability promises. The project owner wants SaveSlot to stay a beta (0.x) for as long as they wish, with no 1.x version planned or named unless they say so explicitly.

## Decision

- Every milestone is a 0.x version. The release-hardening milestone is **v0.10** and ships `0.10.0` (with `0.10.0-rc.K` release candidates); its plan lives in `docs/phases/v0.10/`.
- Docs, plans, ADRs, code comments and UI never promise or schedule a 1.x version. Work that was "post-1.0" is "after v0.10"; work that could "slip to 1.1" slips to a later milestone.
- The stability promises the roadmap made for 1.x (config formats readable by later versions, action names kept, extractor template context additive only) apply from v0.10 on.
- A 1.0 (or any 1.x) is introduced only when the owner explicitly asks for it, with its own ADR.

## Consequences

- Under Semantic Versioning, 0.x carries no compatibility guarantee by itself; the promises above are SaveSlot's own, stated in the roadmap's §11.
- Milestones after v0.10 continue as v0.11, v0.12, … .
- The roadmap is `docs/roadmap.md` (was `roadmap-v1.md`) and the Phase 18 plan is `phase-18-release.md` (was `phase-18-v1-release.md`).
