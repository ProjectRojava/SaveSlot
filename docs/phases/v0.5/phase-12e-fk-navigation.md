# Phase 12e: Foreign-key navigation (GR-4)

| | |
|---|---|
| **Parent** | [Phase 12](phase-12-grid-pro.md) §12.5 |
| **Depends on** | 12d (filtered table tabs) |
| **Unblocks** | Phase 14 virtual FKs |
| **Size** | M |

## Work

- [x] On an FK cell, "Go to referenced row" (`Ctrl+B`) opens the referenced table filtered to the key (new tab or reuse, per setting).
- [x] "Show referencing rows": menu of FKs pointing at this table; opens a filtered tab or a **detail split** below the grid that follows the selected row.
- [x] The FK lookup is one function over the model so Phase 14's virtual FKs plug in.

## Tests

- Unit: navigation filter plan for single and composite FKs, NULL FK values.
- Integration on PG, CRDB, SQLite: the generated queries return the referenced/referencing rows.

## Implementation notes

- ADR-040. `saveslot-core::fk_nav`: `fk_links(&TableDescription)` (the single lookup, both directions, Phase 14's hook; it reads the table description rather than the explorer's model, which may not be loaded), `outgoing_through`, `row_filters` (typed `=` per column pair; `NavError::{NullKey, MissingValue}`).
- App: `data_tab/fk.rs` (`DataTabEvent::{Navigate, Back}`, picker, back button, detail split), `PagedTableDelegate::value_by_name` (shown value for outgoing, stored value for incoming), `Workspace::navigate_fk`/`create_table_tab`, setting `data.fk_open_in_new_tab`. Actions `GoToReferencedRow` (Ctrl/Cmd+B in the grid) and `ShowReferencingRows` (menu). The detail view runs on its own data session (`detail_tab_id`), closed with the split or the tab.
- Tests: `fk_nav::tests` (single, composite, incoming, NULL, missing value); conformance `fk_navigation.rs` (PG, CRDB, SQLite: referenced and referencing rows through a composite key); UI `from_an_order_go_to_its_customer_back_and_on_to_the_customers_orders` (PG, CRDB) and `the_detail_split_follows_the_selected_customer_and_closes_with_the_tab` (PG).
- Not verified: the picker, back button and detail split have not been seen in a real window; the tests dispatch the actions directly.

## Acceptance

Criterion 3: from an `orders` row, go to the referenced customer and back; the detail split shows a customer's orders following selection.
