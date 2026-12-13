# Phase 14q: Diagram model, layout and export

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.13 |
| **Depends on** | 14a (S20, ADR-059) |
| **Unblocks** | 14r |
| **Size** | L |

## Goal

The `saveslot-diagram` crate: scene description, automatic layout and export, with no UI (SC-9, SC-10).

## Work

- [ ] **New crate `saveslot-diagram`** (no GPUI), with a scene built from the model:
  - Nodes, and detail levels (all columns, keys only, names only).
  - Related tables to depth N.
  - Edges with crow's-foot cardinality from nullability and uniqueness.
  - Edges are an input list with a `virtual` flag, so 14p's keys plug in without changes here.
- [ ] **Layout:** layered, with orthogonal edge routing, as S20 decided. It is deterministic and runs off the UI thread.
- [ ] **Export:** SVG and PNG (rendered from the same scene description, with the rasteriser S20 chose), Mermaid `erDiagram`, PlantUML and DBML.

## Tests

- Layout: deterministic snapshots (positions rounded) for small graphs.
- Snapshot: each export format.

## Acceptance

The ER diagram of the 200-table subset of the large fixture lays out in < 2 s, and its Mermaid export renders in a Mermaid viewer.
