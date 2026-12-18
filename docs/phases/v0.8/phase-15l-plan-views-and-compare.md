# Phase 15l: Plan diagram, flame graph, compare and DistSQL

| | |
|---|---|
| **Parent** | [Phase 15](phase-15-insight.md) §15.8 |
| **Depends on** | 15k; Phase 14 (`DiffView` text mode, `saveslot-diagram`) |
| **Unblocks** | — |
| **Size** | L |

## Goal

See where a plan spends its time at a glance, see what changed between two runs, and see how CockroachDB distributes a query (VZ-3 diagram and flame graph, VZ-4, VZ-6).

## Work

- [ ] **Diagram mode:** top-down boxes (operation, relation, rows, self time), edge thickness by rows, colour by self time; pan, zoom, select a node to see its details. Layout per ADR-075 (tree layout, or `saveslot-diagram` generalised to graphs).
- [ ] **Flame graph:** width by total time, ordered by tree position, self time shown; hover for details; click to zoom into a subtree.
- [ ] **Compare** (VZ-4):
  - Choose two plans: **Compare with previous run** (the console's last plan of the same statement) or any two plan tabs.
  - Side by side with nodes matched (15j): matched nodes aligned, added and removed ones marked, deltas in rows and time highlighted.
  - A raw text diff in `DiffView`'s text mode as a second view.
- [ ] **DistSQL** (VZ-6, CockroachDB, `Capabilities` flag from ADR-075): nodes per SQL instance, processors and streams as a graph from the data S22 decodes. The server's URL can be copied, or opened by the user after a note that it shows the plan on an external site; SaveSlot never fetches it.
- [ ] Rendering stays off the main thread except painting; large plans keep 60 fps pan and zoom.

## Tests

- Snapshot: deterministic layout for small plans (rounded positions); flame graph geometry.
- Unit: compare on plans before and after an index is added (matching, deltas).
- Perf: a 500-node plan renders in under 300 ms (layout and first paint), measured in a real window on a GPU (S19's lesson).
- UI: switching modes keeps the selected node; Compare with previous run opens the comparison; DistSQL appears only where the capability is set.

## Acceptance

Parent criterion 4: plans from every supported PostgreSQL version, both CockroachDB majors and SQLite render in every mode, and a 500-node plan renders in under 300 ms in a real window.

## Docs

`docs/user/query-performance.md`: diagram and flame graph, comparing plans, the DistSQL diagram.

## Status

Done: diagram, flame graph and a compare list with matched, added and removed nodes. Open: pan, zoom and click-to-zoom, the side-by-side layout and `DiffView` text mode, DistSQL, the 500-node render measurement in a real window.
