# Phase 14r: Diagram view

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.13 |
| **Depends on** | 14a (S19), 14p, 14q |
| **Unblocks** | Nothing |
| **Size** | L |

## Goal

See and arrange an ER diagram in SaveSlot (SC-9).

## Work

- [ ] **Opening:** **Show diagram** from an explorer selection or a schema, with an option to include related tables to depth N.
- [ ] **Nodes:** table boxes with a `schema.name` header, and columns with primary key, foreign key, unique and nullable markers and their types. Detail levels: all columns, keys only, names only.
- [ ] **Edges:** foreign keys and virtual foreign keys (14p), drawn differently. Hovering a table highlights its edges.
- [ ] **Interaction:**
  - Pan and zoom, and a mini-map.
  - Drag tables. Positions are saved per diagram, in a user-level file until Phase 17 adds workspaces.
  - Re-layout, and add or remove tables.
  - Select a table to open or inspect it.
- [ ] **Export** from the view, using 14q.

## Tests

- UI: open from a selection and from a schema; dragged positions survive reopening.
- Benchmark: pan and zoom frame times on the 200-table fixture, measured in a real window.

## Acceptance

The ER diagram of the 200-table subset pans and zooms at 60 fps, measured in a real window.

## Docs

`docs/user/schema-tools.md`: diagrams.
