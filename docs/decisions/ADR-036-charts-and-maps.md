# ADR-036: Charts use GPUI Kit over downsampled series; maps are a SaveSlot canvas

- **Status:** Accepted (Phase 12a, from spikes S15 and S16 in `spikes.md`). §2 and §3 amended by [ADR-047](ADR-047-one-chart-renderer.md): one SaveSlot renderer draws every chart kind. §5 and §6 detailed by [ADR-048](ADR-048-map-tiles-and-geo-view.md): tiles, SRIDs and grid sync.

## Context

Phase 12 adds a chart tab (VZ-1: line, bar, area, scatter, pie, several series, date axes, legend, tooltips, PNG/SVG export, 100k points at 60 fps) and a geo tab (VZ-2: points, lines and polygons from PostGIS/CockroachDB geometry or lat/lon columns, optional tiles).

S15 found that GPUI Kit 0.12 has `LineChart`, `AreaChart` (several series), `BarChart`, `PieChart` and tooltips, and that every chart walks its whole data set on every frame (≈ 13 ms line, 18 ms area, 36 ms bar at 100k points, the same with and without panning; ≈ 2 ms at 10k). It has no scatter chart, no legend, no continuous or time x scale (the x axis is categorical, evenly spaced by index), a single series per line chart, and no export; GPUI's `render_to_image` is test-only and not implemented on Linux. Its plot primitives (`Plot` trait, `ScaleLinear`, line/area shapes, path cache) are public in `gpui-base`.

S16 found that `wkb` 0.9 reads EWKB as PostGIS and CockroachDB send it (SRID and Z flags) but does not expose the SRID; `wkt` 0.15 does not accept the `SRID=…;` EWKT prefix; `geozero` fails on empty points. Painting 100k points costs ≈ 150 ms as one quad each and ≈ 33 ms as one uncached path; 10k points cost ≈ 2 ms as a path.

## Decision

1. **Downsample before drawing.** `saveslot-core::chart` turns a result into series and reduces each to at most ~2 points per horizontal pixel (per pixel bucket: first, min, max, last, keeping the source row index of each). The chart gets a few thousand points whatever the result size; panning, zooming and resizing re-bucket from the full series. Tooltips and grid sync use the kept row indices, so a hovered point is always a real row.
2. **GPUI Kit charts where they fit**: line (one `LineChart` per series, overlaid on shared axes we compute), area (native multi-series), bar and pie. Category x axes use them as they are.
3. **A SaveSlot `Plot` for what is missing**, in `saveslot-app::chart` on `gpui-base`'s public plot primitives: scatter, and line/area over a continuous numeric or time x axis (`ScaleLinear` over epoch values with date-aware tick formatting). The legend is an ordinary element above the plot.
4. **Export without GPUI rendering**: SVG is written by SaveSlot from the same downsampled series (pure function, snapshot-tested); PNG rasterises that SVG with `resvg`, which GPUI already pulls into the build (0.49), so no new crates are compiled.
5. **Geometry parsing in `saveslot-core`** with `wkb` + `geo-types` (MIT/Apache-2.0, pure Rust; they bring `geo-traits`, `byteorder`, `num-traits` and `num_enum`, whose derive pulls `toml_edit` at build time), reading the EWKB SRID from the header ourselves. WKT input (user-entered, lat/lon text) strips an `SRID=n;` prefix before `wkt` parses it. Empty geometries are kept and skipped when drawn. Not the full `geo` crate (algorithms we do not need) and not `geozero`.
6. **Maps are a canvas in `saveslot-app::geo`**, not tiles by default. Reprojection is EPSG:4326 ↔ 3857 only (two formulas in core); other SRIDs plot as plain planar coordinates with a note. Geometry is drawn as cached paths per view; above ~20k points, while panning, points are binned to occupied 2-pixel cells so the work is bounded by the screen, not the row count. Tiles are opt-in with a user-entered XYZ URL template and attribution, fetched only when enabled (privacy, documented in `docs/user/`).

## Consequences

- 12l is mostly SaveSlot code on GPUI Kit primitives rather than configuration of GPUI Kit charts; the 60 fps target depends on downsampling, not on GPUI Kit getting faster. Upstream improvements (scatter, time axis, legend) can replace parts of `saveslot-app::chart` later.
- New dependencies: `wkb`, `geo-types` (`saveslot-core`), `resvg` as a direct dependency of `saveslot-app` at GPUI's version. They are added by the subphases that use them (12b/12m, 12l), not here.
- Spike numbers are from the headless harness on one Linux machine (CPU layout and paint, not GPU frames); 12l and 12m re-measure in a real window.
