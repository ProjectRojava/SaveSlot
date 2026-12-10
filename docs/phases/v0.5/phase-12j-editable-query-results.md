# Phase 12j: Editable query results (GR-15)

| | |
|---|---|
| **Parent** | [Phase 12](phase-12-grid-pro.md) §12.10 |
| **Depends on** | Phase 11 (statement origin) |
| **Unblocks** | none |
| **Size** | M |

## Work

- [ ] Editable when every result column comes from one base table (or is a read-only computed column) and the table's identity columns are present; from column origins (`table_oid`, `column_id`) plus `saveslot-lang` analysis.
- [ ] Non-editable results explain why in the banner (multiple tables, aggregates, missing identity).
- [ ] Edits go through the same `TableDescription`/`RowIdentity` contract (ADR-009) and apply path as table tabs.

## Tests

- Unit: origin analysis table tests.
- Integration on PG, CRDB, SQLite: editing a single-table result applies; a join is refused with a reason.

## Acceptance

Criterion 6: `SELECT id, email FROM users WHERE …` is editable; a join result is not, with a reason.
