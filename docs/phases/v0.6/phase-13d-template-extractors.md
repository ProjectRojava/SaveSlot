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

- [x] Template extractor on the 13b sink trait, per ADR-050: `header()`, `row(row)` and `footer()` macros called on one captured state per batch, fuel per batch, capped output; helpers (`quote_ident`, `quote_literal`, `json`, `csv_escape`, `xml_escape`, `md_escape`, `format_number`, `format_date`).
- [x] `extractors/` folder in the config directory, loaded at start and on change; shipped examples (Markdown with alignment, PHP array, Python list of dicts, `COPY` text format, Confluence table).
- [x] Editor tab with live preview on the current result; errors point to the template line.
- [x] Template extractors listed in Export and Copy as.
- [x] `docs/user/extractors.md`: the context and helpers, marked "stable from v0.10".

## Tests

- Sandbox: file access, network, infinite loops and output floods are refused with a clear error.
- Snapshot of each shipped example over the type fixture.

## Acceptance

Criterion 3: a Python list-of-dicts template exports a 1M-row result with flat memory.

## Notes

- The engine is `saveslot-transfer::template`; ADR-050 has an amendment for the details settled during implementation (per-batch environments, `row(row, row_index)`, lowercase booleans, the output counter, `extension`).
- "Loaded at start and on change" is done by reading the folder each time a list is shown (Copy as menu, Export dialog, Templates tab), with compiled templates cached by source. No file-watcher dependency.
- Copy with a template works on a table grid selection. The query result footer keeps its fixed Copy as buttons; its rows reach templates through Export.
- Acceptance (criterion 3): `export_perf::a_million_rows_stream_through_a_python_template_with_flat_memory` (ignored, release): PostgreSQL 1M rows, 116 MB in 4.5 s, RSS +25 MB; CockroachDB +10 MB.
- Not verified in a real window: the Templates tab and the new menu entries were exercised through UI tests and direct calls only.
