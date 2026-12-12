# Phase 14m: Diagram model, layout and export

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.9 |
| **Depends on** | 14a (S20), 14l |
| **Unblocks** | 14n |
| **Size** | L |

## Goal

The `saveslot-diagram` crate: scene description, automatic layout and export, with no UI (SC-9, SC-10).

## Work

- [ ] New crate `saveslot-diagram`: nodes, edges (FK and virtual FK, crow's-foot cardinality from nullability/uniqueness), detail levels, related tables to depth N.
- [ ] Layered layout with orthogonal edge routing, as decided by S20, runnable off the UI thread.
- [ ] Export: SVG and PNG (rendered off-screen from the same scene description), Mermaid `erDiagram`, PlantUML, DBML.

## Tests

- Layout: deterministic snapshots (positions rounded) for small graphs.
- Snapshot: each export format.

## Acceptance

The 200-table subset of the large fixture lays out in < 2 s, and the Mermaid export renders in a Mermaid viewer.
