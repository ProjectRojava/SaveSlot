# Phase 14j: DiffView text mode

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.10 |
| **Depends on** | Phase 12 (`DiffView`), Phase 11 (highlighting) |
| **Unblocks** | 14k |
| **Size** | M |

## Goal

Extend the shared `DiffView` to compare text (WS-6).

## Work

- [ ] Extend Phase 12's `DiffView` with a text mode: side-by-side and unified, word-level highlights, syntax highlighting, navigation, used by compare, local history (Phase 17), plan comparison (Phase 15).

## Tests

- Property: line and word diffs reconstruct both inputs, including multi-byte text.
- UI: navigation and switching between side-by-side and unified.

## Acceptance

Two DDL texts show side by side and unified, with word-level highlights and next/previous navigation.
