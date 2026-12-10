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

## Implementation notes

- Core (ADR-044): `ColumnMeta::origin` is a `ColumnOrigin` (`Oid { table, column }` or `Named { schema, table, column }`). `result_edit`: `QueryShape`, `NotEditable` (typed reasons), `origin_table`, `origin_columns`, `result_edit` (columns behind each result column, identity positions; expressions and repeated columns read-only). Table tests.
- Lang: `query_shape(sql, dialect)` classifies the outer statement (single table, join, grouped/distinct, set operation, derived, not a select). Table tests.
- Drivers: PG/CRDB fill origins from the prepared statement's columns (exec, bounded and streaming paths); SQLite via rusqlite's `column_metadata` feature. Catalog query `OriginTable` (by oid, shared by CockroachDB) and `SessionHandle::origin_table`. Conformance test `column_origins.rs` on all three engines.
- App: `grid/result/editing.rs` (`ResultEditing`: change set, errors, set/revert/delete by row identity, edited-cell display); `query_tab/result_edit.rs` (status after each run, banner, value editor on double-click, context-menu actions, review and apply on the console's session, refused while a transaction is open, re-run and replace after apply). Results with pending edits survive the next run; close tab, disconnect and quit ask first. Result grids now find their tab by entity rather than a captured index.
- Tests: UI `a_single_table_result_is_edited_and_a_join_is_refused_on_both_servers` (PG, CRDB), `…_on_sqlite`, `applying_is_refused_while_the_console_has_a_transaction_open`.
- Not verified: nothing here has been seen in a real window. Edits were driven through the delegate and query-tab methods (the context menu's actions and the value editor dialog were not clicked); the close/disconnect/quit dialogs have no test.
