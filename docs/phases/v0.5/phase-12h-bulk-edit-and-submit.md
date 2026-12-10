# Phase 12h: Bulk editing and submit modes (GR-9, GR-10)

| | |
|---|---|
| **Parent** | [Phase 12](phase-12-grid-pro.md) §12.8 |
| **Depends on** | 12f (range selection) |
| **Unblocks** | none |
| **Size** | M |

## Work

- [ ] Set value / NULL / DEFAULT for all selected cells.
- [ ] Fill down (`Ctrl+D`); clone row (new insert pre-filled, identity columns cleared or defaulted); delete selected rows.
- [ ] Paste TSV/CSV into existing rows (updates aligned to the selection) or as new rows (inserts); preview dialog with column mapping when counts differ.
- [ ] Auto-submit mode: each committed row edit applies immediately (same planner, one transaction per row); never on by default for production-tagged profiles; the status bar shows "Auto-submit".

## Tests

- Unit/property: TSV/CSV paste parsing (quotes, embedded newlines, UTF-8), paste alignment.
- Integration: 1,000 pasted rows apply in one transaction; auto-submit refuses read-only profiles.

## Acceptance

Criterion 5: pasting 1,000 TSV rows creates 1,000 pending inserts, applied in one transaction under the v0.1 safety model.
