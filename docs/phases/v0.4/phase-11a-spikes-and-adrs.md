# Phase 11a: Spikes and decisions

| | |
|---|---|
| **Parent** | [Phase 11](phase-11-language-engine.md) §11.1 |
| **Depends on** | Phase 10 |
| **Unblocks** | 11b (parser ADR), 11h and 11k (highlighting ADR, S14 outcome), 11i (formatter ADR) |
| **Size** | M |

## Goal

Settle the decisions that every later subphase builds on, and find out early whether GPUI Kit's `Editor` can host the IDE features. No product code ships here.

## Work

- [ ] **Spike S14: GPUI Kit `Editor` hooks.** For each hook, demonstrate it or document the gap: completion menu with custom items (icon, detail, doc side panel), hover popover, diagnostic underlines (severity, message), inlay hints, code actions menu, multi-cursor and column selection, folding ranges, programmatic selection set, semantic token colouring over tree-sitter. Record results in `docs/decisions/spikes.md`.
- [ ] **Go/no-go gate:** more than two hooks missing and upstream won't take them in time → write the fallback plan (SaveSlot-owned editor element on GPUI Kit text primitives), re-size 11k and 11l, and stop for a re-plan. Do not build on workarounds that would block Phase 15.
- [ ] **ADR-022: parser architecture.** Hand-written recursive descent emitting `Start/Token/Finish/Error` events into `rowan`; one `SyntaxKind` enum for all dialects; dialect differences as feature flags plus keyword tables; opaque-statement fallback.
- [ ] **ADR-023: highlighting source.** Semantic tokens from `saveslot-lang` replace tree-sitter for SQL; tree-sitter stays for JSON and Markdown.
- [ ] **ADR-024: formatter style model.** Settings keys and defaults (`code-style.toml`).
- [ ] Decide crate layout and update `scripts/check-deps.sh` and CLAUDE.md: `saveslot-sql` (no workspace deps) and `saveslot-lang` (→ `saveslot-sql`, `saveslot-model`, `saveslot-core`); `saveslot-app` may depend on both.
- [ ] Check `rowan` version and licence (the registry shows an alpha); pin exactly, or document the fallback of a small in-tree green tree.

## Acceptance

1. A spike table lists each of the eight hooks as works / needs upstream / missing, with evidence.
2. The go/no-go decision is written down.
3. ADR-022 to ADR-024 merged; CLAUDE.md "next free ADR" updated.

## Definition of done

Decisions recorded; 11b can start without open architecture questions.
