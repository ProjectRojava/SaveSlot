# ADR-070: ER diagrams

- **Status:** Accepted (Phases 14q and 14r).

## Decision

1. **`saveslot-diagram` is a pure crate** → `saveslot-model`, `saveslot-core`: catalog, scene, layout, routing and exports. `saveslot-app` draws it; nothing else depends on it.
2. **Layout is SaveSlot's own layered layout**, the fallback S20 named: cycles are broken in a depth-first walk, a table's column is the longest way to it, a few barycentre passes order the columns, and each table is placed level with what it references. Connected groups are packed beside one another and edges have three orthogonal segments. S20 had chosen `rust-sugiyama`; 0.4.0 was found to loop forever on small graphs with cycles (two are now tests), which ordinary foreign keys can form.
3. **Text is measured by character count**, so a layout does not depend on installed fonts.
4. **Cardinality:** the referencing end is "zero or one" when the key's columns are exactly a primary key, unique constraint or whole unique index, else "zero or many". The referenced end is "zero or one" when a referencing column is nullable, else "one".
5. **Related tables** are found breadth first in both directions, over real and virtual keys. Partitions are represented by their parent; views are not shown.
6. **Exports escape names from the server.** Mermaid allows only one word for an attribute's type and name, so other characters are rewritten and the real name kept as a comment. PNG is drawn by `resvg` (the version GPUI builds) from the SVG and capped at 8192 px a side, and the user is told when it was shrunk.
7. **A diagram is named by what it was opened from** (database, schema and table), and its detail level, depth, added and removed tables and dragged positions are kept in `diagrams.toml`, per profile, like `virtual.toml`. Positions are saved only after a drag; tables without one go to the right of those with one.
8. **The schema is read when the diagram opens**, at `Structure` level, with every schema it references.

## Consequences

A table in another schema that references the diagram's schema is found only if that schema is also referenced from it. Routes do not go round boxes that lie between their ends. The explorer has no multiple selection, so "from a selection" means one table and its relations; others are added by name. The 60 fps target (S19) is still unmeasured: it needs hardware rendering. That the Mermaid export renders in a viewer has not been checked either. `diagrams.toml` is rewritten on the UI thread after a drag, as `virtual.toml` is after a change. While panning, and below 55 % zoom, only table names are drawn.
