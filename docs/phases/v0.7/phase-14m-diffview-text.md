# Phase 14m: DiffView text mode

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.9 |
| **Depends on** | Phase 12 (`DiffView`), Phase 11 (highlighting) |
| **Unblocks** | 14o; Phase 15 (plan comparison), Phase 17 (local history) |
| **Size** | M |

## Goal

Extend the shared `DiffView` (ADR-045) to compare text (WS-6).

## Work

- [ ] A text mode for Phase 12's `DiffView`:
  - Side-by-side and unified layouts.
  - Word-level highlights and syntax highlighting.
  - Next and previous difference (F7 / Shift+F7).
- [ ] Line and word diffing in `saveslot-core`, with no UI.

## Tests

- Property: line and word diffs reconstruct both inputs, including multi-byte text, and never split a character.
- UI: navigation, and switching between side-by-side and unified.

## Acceptance

Two DDL texts show side by side and unified, with word-level highlights and next/previous navigation.
