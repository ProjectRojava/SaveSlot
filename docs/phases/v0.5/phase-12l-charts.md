# Phase 12l: Charts (VZ-1)

| | |
|---|---|
| **Parent** | [Phase 12](phase-12-grid-pro.md) §12.12 |
| **Depends on** | 12a (S15), 12b |
| **Unblocks** | none |
| **Size** | L |

## Work

- [ ] Chart tab on any result: type picker, X column, Y series (several), group-by split, aggregation (none/sum/avg/count/min/max), sort.
- [ ] Date axis detection; legend; tooltip; export PNG/SVG.
- [ ] Chart settings saved with pinned results.

## Tests

- Unit: series building and aggregation from typed values.
- UI: chart configuration persists with a pinned result.

## Acceptance

Criterion 7 (charts): 100k points pan and hover at 60 fps. Measured by hand in a real window; reported with the machine.
