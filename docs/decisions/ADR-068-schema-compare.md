# ADR-068: Schema compare sides, ticking and snapshots

- **Status:** Accepted (Phase 14o).

## Decision

1. **A side is one schema** of the current connection, a snapshot, or a folder of `.sql` files (ADR-067). Schemas are matched by name, so the two sides must hold the same one. To compare two data sources, save a snapshot in one and pick it in the other.
2. **Files are read in the other side's dialect**, and only the other side's schema of them is compared. A folder that defines nothing in that schema is refused, not treated as "drop everything". Statements that are not read are shown above the result.
3. **Ticking is closed under dependencies** (`saveslot_schema::Migration`): ticking a change ticks what it needs, unticking one unticks what needs it. Destructive changes start unticked, and so does what needs them. What is replaced is a drop and a create (a view, trigger, routine, index, constraint or key, or a partition that moves), and the two are ticked and unticked together (`Change::together`), so nothing that exists on both sides is dropped without being made again. If the new version needs a change that starts unticked, both halves start unticked, and so does what needs the drop: the script does less, and the list shows it. Something that is the same on both sides, and only made again because its table changes, comes back as it was and waits for nothing. Which table a view reads a column from is taken from its text; where the text does not say, it counts as reading it. Filters only hide rows; hidden ticked changes stay in the script, and the toolbar counts them.
4. **The script is text only:** copy, open in a console, or save. Its header names the two sides (profile, database and schema names, or a folder) and the time. It is never run from the tab.
5. **Snapshots** are rows of `saveslot.db` (migration 7) holding the model cache's codec. A snapshot from another model version is listed as unreadable and kept, unlike the cache, which is rebuilt.

## Consequences

Comparing several schemas at once, and two live data sources without a snapshot, are not offered.
