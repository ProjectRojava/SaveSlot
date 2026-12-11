# ADR-040: Foreign-key navigation reads the table description and reuses value filters

- **Status:** Accepted (Phase 12e). Builds on ADR-009 (table descriptions), ADR-037 (filter by value).

## Context

Phase 12e adds **Go to referenced row** (Ctrl/Cmd+B on a foreign-key cell), **Show referencing rows** and a **detail split** that shows a row's referencing rows below the grid. The phase asks for one lookup function so Phase 14's virtual foreign keys can plug in.

Two sources know a table's foreign keys: the object model (ADR-019), loaded per database by the explorer and possibly absent or still loading, and the table description (`TableDescription`, ADR-009), which every data view fetches when it opens and which lists both outgoing keys and the keys of other tables that point at it (`referenced_by`).

Navigation has to open another table showing only the linked rows. That needs a filter with the row's key values.

## Decision

- **One lookup:** `saveslot_core::fk_nav::fk_links(&TableDescription)` returns every link of a table in both directions as `FkLink { direction, columns, other, other_columns }`. It reads the description, which the data view always has, instead of the model, which may not be loaded. Phase 14 adds virtual keys here, as extra links merged into the same list.
- **Navigation is filtering:** `row_filters` turns one row's values into `ValueFilter`s (`=` per column pair, typed with this table's column types), and the target tab shows them as ordinary value filters. Values are bound parameters (ADR-037); keyset paging, counts and exports honour them, and the user can remove the chips. A NULL in a key column navigates nowhere (`MATCH SIMPLE`: such a row references nothing), and says so.
- **Values used:** going to the referenced row uses the value the grid shows, including an unapplied edit; referencing rows use the stored value, since other tables reference what is saved.
- **Tabs:** the table's open tab is reused by default (its value filters are replaced, behind the pending-changes guard); the setting `data.fk_open_in_new_tab` opens a new tab each time. The navigated tab gets a **Back to …** button; the workspace's tab history (Back/Forward) works as for any tab switch.
- **Detail split:** a second data view below the grid, for one incoming link, on its own data session (id = the tab's id with bit 62 set; tab ids never reach it), closed with the split or with the tab. Its value filters follow the selected row and change only when the row's key does. A detail cannot open a detail of its own.

## Consequences

- Navigation works as soon as the data view has its description, with or without the explorer's model.
- A navigated tab is a normal filtered table: editing, export and further navigation work unchanged.
- The detail split costs one more connection while it is open.
