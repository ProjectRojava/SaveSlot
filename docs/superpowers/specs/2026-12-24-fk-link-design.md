# Foreign-key values look like links

Issue: [#16](https://github.com/ProjectRojava/SaveSlot/issues/16). Small change.

## Intent

Foreign-key navigation exists (Ctrl/Cmd+B, ADR-040) but nothing in the grid says a value can be
followed. Make those values look navigable and followable with the mouse. (The "so that people
discover it" reading is an assumption, not something the issue states.)

## Behaviour

- In the table data grid, a value in an outgoing foreign-key column (database or virtual key) is
  drawn in the theme's link colour, underlined.
- **Cmd+click** (macOS) or **Ctrl+click** (elsewhere) on the value selects the cell and follows the
  key, exactly as Ctrl/Cmd+B does: same filters, same tab reuse setting, same pending-changes
  guard, same Back button.
- Plain click, double-click, Shift+click and drag behave as today.
- Hovering the value shows the hand pointer and a tooltip: "Cmd+click to open `<table>`" (Ctrl+click
  elsewhere).
- NULL, loading and in-edit cells are not links. Modified, inserted, deleted and error tints and
  the selection outline stay; the link style sits on the text only.
- Composite keys: every column of the key is a link to the same row. A column in two keys follows
  the first, as Ctrl/Cmd+B does.

## Changes from the issue

The issue asks for a button next to each value. A link replaces it: no width taken from cells and
no clutter with several relation columns. Note this on the issue.

## Non-goals

- Query results in consoles (they have no foreign-key navigation today).
- Incoming links ("Show referencing rows") on primary-key values.
- Record and other non-table views.
- A picker for a column in two keys.

## Approaches

| Approach | Trade-off |
|---|---|
| Button on each value, or on hover (the issue) | Obvious, but takes width and adds clutter |
| Link; plain click follows | Behaves like a web link, but takes over click-to-select |
| **Link; Cmd/Ctrl+click follows (chosen)** | Selecting and editing unchanged; a plain click on a link does nothing new, so the tooltip has to explain |

The owner chose Cmd/Ctrl+click.

## Left to the builder

- Which columns are links comes from `fk_nav::fk_links` and `outgoing_through`; do not work it out
  again, and do not recompute it per cell per frame.
- Reuse the existing `GoToReferencedRow` path; no second navigation path.
- Tests: a UI test that the modified click navigates and a plain click only selects.
- ADR-093, `docs/user/search-and-navigation.md` and `CHANGELOG.md`.
