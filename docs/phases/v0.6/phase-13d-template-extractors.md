# Phase 13d: Template extractors (IO-2)

| | |
|---|---|
| **Parent** | [Phase 13](phase-13-data-movement.md) §13.3 |
| **Depends on** | 13a (ADR-050), 13c |
| **Unblocks** | none |
| **Size** | M |

## Goal

Users write their own export formats as sandboxed templates that stream, and use them from Export and Copy as.

## Work

- [ ] Template extractor on the 13b sink trait, per ADR-050: `header()`, `row(row)` and `footer()` macros called on one captured state per batch, fuel per batch, capped output; helpers (`quote_ident`, `quote_literal`, `json`, `csv_escape`, `xml_escape`, `md_escape`, `format_number`, `format_date`).
- [ ] `extractors/` folder in the config directory, loaded at start and on change; shipped examples (Markdown with alignment, PHP array, Python list of dicts, `COPY` text format, Confluence table).
- [ ] Editor tab with live preview on the current result; errors point to the template line.
- [ ] Template extractors listed in Export and Copy as.
- [ ] `docs/user/extractors.md`: the context and helpers, marked "stable from v0.10".

## Tests

- Sandbox: file access, network, infinite loops and output floods are refused with a clear error.
- Snapshot of each shipped example over the type fixture.

## Acceptance

Criterion 3: a Python list-of-dicts template exports a 1M-row result with flat memory.
