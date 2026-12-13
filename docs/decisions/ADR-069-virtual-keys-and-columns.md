# ADR-069: Virtual foreign keys and columns

- **Status:** Accepted (Phase 14p).

## Decision

1. **They live in `virtual.toml`** (user config, per profile id, versioned, atomically written; an unreadable file is renamed aside and reported, never overwritten).
2. **They never enter `TableDescription` or the object model**, so editability, row identity, diff, compare, drop preview and generated SQL cannot see them. The consumers take them beside the model: `fk_nav::fk_links`, `ModelSnapshot::with_virtual_keys` (join completion), the dependencies view and the data grid.
3. **A virtual column's expression must be exactly one expression**: balanced parentheses that close only at the end of the wrapper, no top-level comma, semicolon, comment or parameter, and `SELECT (<expr>)` parses without errors. It is checked when declared and again when a page query is built, because the file can be edited by hand. It is not restricted to side-effect-free functions: like the filter bar, it is SQL the user wrote, run on every page read, and a read-only session still refuses writes.
4. **The data grid shows them after the table's columns**, selected by `PageRequest::computed` as `(expr)::text AS name`. The grid marks them by name and leaves them out of everything that writes SQL about the table or runs a condition on it: editing, delete checks, cloning, pasting, sorting, value and quick filters, `ORDER BY`, export, search, SQL copy formats and copy templates.
5. **A change of declarations reaches an open table at once**, unless it has pending changes or a cell being edited; then after those are gone.

Rejected: showing virtual columns only in a console query (`SELECT *, (expr) AS name`). It needs no exclusions in the grid, but the column is wanted beside the rows being browsed. Also rejected: wrapping the table in a subquery so sorts and filters could see the alias; `*` omits the hidden row keys, and the expression would reach every statement built on the table.

## Consequences

A virtual column cannot be sorted or filtered on, is shown as text (so it is not treated as a number by the figures for a selection), and an expression the server rejects makes the table fail to load until it is removed. It must give one value per row. Not done: a marker in the explorer tree, and the quick action on a frequent join. Diagrams draw virtual keys (ADR-070).
