# Phase 12m: Geo viewer (VZ-2)

| | |
|---|---|
| **Parent** | [Phase 12](phase-12-grid-pro.md) §12.12 |
| **Depends on** | 12a (S16), 12b |
| **Unblocks** | none |
| **Size** | M |

## Work

- [ ] Geo tab when a geometry/geography column exists or lat/lon numeric columns are chosen: points, lines, polygons.
- [ ] Selection syncs with the grid.
- [ ] Tile layer opt-in: configurable XYZ URL template and attribution text; off by default; documented in `docs/user/` (privacy).

## Tests

- Unit: geometry extraction, 4326 ↔ 3857 projection, view fitting.
- Integration: PostGIS fixture renders (PG only; CRDB spatial types where available).

## Acceptance

Criterion 7 (maps): the geo tab renders the PostGIS fixture.
