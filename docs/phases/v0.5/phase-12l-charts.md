# Phase 12l: Charts (VZ-1)

| | |
|---|---|
| **Parent** | [Phase 12](phase-12-grid-pro.md) §12.12 |
| **Depends on** | 12a (S15), 12b |
| **Unblocks** | none |
| **Size** | L |

## Work

- [ ] Chart tab on any result: type picker, X column, Y series (several), group-by split, aggregation (none/sum/avg/count/min/max), sort.
- [ ] Date axis detection; legend; tooltip; export PNG/SVG.
- [ ] Chart settings saved with pinned results.

## Tests

- Unit: series building and aggregation from typed values.
- UI: chart configuration persists with a pinned result.

## Acceptance

Criterion 7 (charts): 100k points pan and hover at 60 fps. Measured by hand in a real window; reported with the machine.

## Implementation notes

- Core (`saveslot-core::chart`, ADR-047): `ChartSettings` (kind, x column or row number, value columns, split, aggregation, category order) with `suggest`; `build` turns typed cells into `ChartData` (category, numeric or time axis; NULL and non-finite values skipped and counted; at most 24 series; pie slices beyond 12 summed into "Other"); `XView` pan and zoom; `downsample` (first/min/max/last per pixel column, real rows only); `ChartLayout` (plot rectangle, nice and calendar ticks, shapes, hover targets; scatter thinned per occupied 2-pixel cell); `to_svg`. Unit tests, a snapshot of an SVG export, and a property test (summing per x keeps the total).
- App (`chart.rs`): `ChartView` with the settings panel, legend, a `canvas` painter over the cached layout, hover tooltip (series, x, value, row), scroll to zoom, drag to pan, double-click to reset; PNG and SVG export (PNG through `resvg` 0.49, now a direct dependency at GPUI's version, rendered at 2×). Series are built on a background thread.
- Console: **Chart** next to the view buttons in a result's footer. The view is created on first use and kept on the result (`ResultBody::Rows::chart`), so a pinned result keeps its chart and settings across runs; when an edited result's query runs again, the chart takes the new rows and keeps its settings.
- Tests: core unit and property tests; app unit tests (PNG rasterisation, colour hex); UI `a_result_charts_and_a_pinned_result_keeps_its_chart_settings` (SQLite).
- Not verified: the chart has not been seen in a real window. Painting, hover, pan and zoom were not exercised by the tests (they drive settings and export by method calls). The 60 fps criterion with 100k points is not measured; the layout's work is bounded by the plot width (a test checks at most two points per pixel column for 100k points). Charts are on console results only, not table tabs.

