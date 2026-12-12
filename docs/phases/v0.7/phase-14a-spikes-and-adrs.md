# Phase 14a: Spikes and decisions

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.1 |
| **Depends on** | Phases 10, 11, 13 |
| **Unblocks** | 14b (diff ADR), 14m (S20), 14n (S19) |
| **Size** | M |

## Goal

Settle what counts as a schema change, and whether the diagram canvas and layout can meet their targets. No product code ships here.

## Work

- [ ] **ADR: diff semantics.** Identity of objects across sides (by name with rename detection as an opt-in heuristic: same columns + different name → "possible rename" suggestion, never automatic); what counts as a change per kind (normalized defaults, normalized check expressions via the formatter, ignoring column order unless asked).
- [ ] **Spike S19: diagram canvas.** GPUI custom element rendering 200 table boxes with columns and 400 orthogonal edges: pan/zoom at 60 fps, hit testing, culling, text at small zoom levels (switch to names-only below a threshold).
- [ ] **Spike S20: layout.** Layered (Sugiyama) layout: evaluate existing crates (e.g. `layout-rs`, `rust-sugiyama`) vs a SaveSlot implementation (cycle removal → layering → crossing reduction → coordinate assignment → orthogonal edge routing). Target < 2 s for 200 tables, off the UI thread.
- [ ] Record where the DDL generator and `saveslot-diagram` sit in the crate graph; update CLAUDE.md and `scripts/check-deps.sh`.

## Tests

- None beyond the spike harnesses (in `spikes/`, outside the workspace).

## Acceptance

1. `docs/decisions/spikes.md` has S19 and S20 with numbers, the machine, and go / limit / fallback.
2. The diff-semantics ADR is written; CLAUDE.md and `check-deps.sh` match the crate decision.
