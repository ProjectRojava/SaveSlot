# ADR-093: Foreign-key values are links, followed with Cmd/Ctrl+click

- **Status:** Accepted (v0.9).

## Context

Following a foreign key exists since ADR-040 (Ctrl/Cmd+B and the context menu), but nothing in the data grid shows that a value can be followed. Issue 16 asks for a button next to each value.

## Decision

1. **A link, not a button.** The value itself is drawn in the theme's link colour and underlined. A button in each cell takes width from the values and clutters a table with several foreign keys.
2. **Cmd+click (macOS) or Ctrl+click follows it, not a plain click.** A plain click selects a cell, a double click edits it and a drag extends the selection; a link that took over the plain click would break all three in those columns. The tooltip says which key to hold.
3. **One navigation path.** The click selects the cell, focuses its grid and dispatches `GoToReferencedRow`, so filters, tab reuse, the pending-changes guard and Back are those of ADR-040.
4. The links are the outgoing keys of `fk_nav::fk_links`, virtual ones included, worked out when the description or the virtual keys change and not while drawing. A column in two keys follows the first, as Ctrl/Cmd+B does.

## Consequences

- A plain click on a link does nothing new, which can surprise; only the tooltip explains it.
- In a composite key with one NULL part, the other parts are still links. Following one says why it leads nowhere.
- Cmd/Ctrl+click on such a value no longer only selects the cell, and Cmd/Ctrl+Shift+click follows it too instead of extending the selection.
- Console results, record and other views, and incoming keys on primary-key values have no links.
