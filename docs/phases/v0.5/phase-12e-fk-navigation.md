# Phase 12e: Foreign-key navigation (GR-4)

| | |
|---|---|
| **Parent** | [Phase 12](phase-12-grid-pro.md) §12.5 |
| **Depends on** | 12d (filtered table tabs) |
| **Unblocks** | Phase 14 virtual FKs |
| **Size** | M |

## Work

- [ ] On an FK cell, "Go to referenced row" (`Ctrl+B`) opens the referenced table filtered to the key (new tab or reuse, per setting).
- [ ] "Show referencing rows": menu of FKs pointing at this table; opens a filtered tab or a **detail split** below the grid that follows the selected row.
- [ ] The FK lookup is one function over the model so Phase 14's virtual FKs plug in.

## Tests

- Unit: navigation filter plan for single and composite FKs, NULL FK values.
- Integration on PG, CRDB, SQLite: the generated queries return the referenced/referencing rows.

## Acceptance

Criterion 3: from an `orders` row, go to the referenced customer and back; the detail split shows a customer's orders following selection.
