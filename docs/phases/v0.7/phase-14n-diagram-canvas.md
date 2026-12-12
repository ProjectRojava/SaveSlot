# Phase 14n: Diagram view

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.9 |
| **Depends on** | 14a (S19), 14m |
| **Unblocks** | Nothing |
| **Size** | L |

## Goal

See and arrange an ER diagram in SaveSlot (SC-9).

## Work

- [ ] Open from explorer selection or schema ("Show diagram"); include related tables to depth N option.
- [ ] Nodes: table boxes with header (schema.name), columns with PK/FK/unique/nullable markers and types; detail levels: all columns, keys only, names only.
- [ ] Edges: FK and virtual FK, crow's-foot cardinality from nullability/uniqueness; orthogonal routing; highlight a table's edges on hover.
- [ ] Interaction: pan/zoom, drag nodes (positions saved per diagram per workspace), re-layout, select → open/inspect, add/remove tables, mini-map.

## Tests

- UI: open from a selection and a schema; dragged positions survive reopening.
- Benchmark: pan and zoom frame times on the 200-table fixture, seen in a real window.

## Acceptance

The 200-table diagram pans and zooms at 60 fps.
