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

## Implementation notes

- Core (`saveslot-core::geo`, ADR-036 §5–6, ADR-048): `GeoSource` (geometry column or lat/lon columns) with `suggest`; `build` reads hex EWKB with `wkb` (SRID from the header), flattens multi-geometries and collections into points, lines and polygons (holes kept), drops Z/M, skips empty parts, counts NULL/unreadable/out-of-range rows, empty geometries and rows in another SRID; EPSG:4326 is reprojected to Web Mercator, 3857 kept, other SRIDs drawn planar. `MapView` (fit with margin, pan, zoom about the pointer), `GeoLayout` (culling, per-pixel simplification, 2-pixel point binning, hit testing with even-odd polygons), and the XYZ tile grid and URL template check. Unit tests and a projection round-trip property test.
- App (`geo.rs`, `geo/tiles.rs`): `GeoView` with a toolbar (location, latitude, longitude, Fit to data), a `canvas` painter over the cached layout, tooltip, scroll zoom, drag pan, double-click fit; it observes the result's `TableState` to highlight selected rows, and a click selects the row in the grid (`ResultSetDelegate::selected_rows`/`select_row`) and scrolls to it. Tiles: `ureq` on four worker threads, oneshot replies, a 384-tile cache, attribution overlay; only when `map.tiles` is on with a valid template and the data is in Web Mercator.
- Console: **Map** in a result's footer when the result has a geometry column or two numeric columns; the map shows beside the grid and is kept on the result like the chart.
- Settings: `[map]` section (`tiles`, `tile_url`, `tile_attribution`), off by default, in Settings → Data.
- Tests: core unit/property tests; store test for the map settings; UI `latitude_and_longitude_map_and_a_click_selects_the_row_in_the_grid` (SQLite) and `the_map_renders_the_postgis_fixture` (`SAVESLOT_TEST_POSTGIS_URL`), which checks the drawn frame; driver tests `postgis_values_become_map_features` and `cockroach_spatial_values_become_map_features`. `dev/docker-compose.yml` has a `postgis` service on port 54322.
- Not verified: the map has not been seen in a real window (the tests check the laid-out frame, not pixels); hover, drag and wheel were not driven by real pointer events; tile downloading was not exercised against a real tile server (no test makes network requests). Performance with very large results is not measured beyond the core binning test (100k points).
