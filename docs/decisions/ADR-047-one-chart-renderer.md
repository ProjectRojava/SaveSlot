# ADR-047: Every chart kind is drawn by one SaveSlot renderer over a layout computed in core

- **Status:** Accepted (Phase 12l). Amends [ADR-036](ADR-036-charts-and-maps.md) §2 and §3; §1 (downsampling) and §4 (export) stand.

## Context

ADR-036 planned GPUI Kit's `LineChart`, `AreaChart`, `BarChart` and `PieChart` where they fit, and a SaveSlot plot only for what they lack (scatter, continuous and time x axes, legend, export). Building 12l showed the split costs more than it saves:

- GPUI Kit's charts compute their own scales. Several series on shared axes means overlaying one `LineChart` per series and making them agree on axes we compute, which their API does not take.
- Every one of them walks all its data each frame (S15), so each would still need our downsampled input. They also need their own hover handling.
- Export must show what the screen shows. With two renderers (GPUI Kit's on screen, ours for SVG), the two drift apart in ticks, spacing and colours.
- Scatter, time axes and the legend, which make up most of the work, were ours anyway.

## Decision

1. **Layout in `saveslot-core::chart`.** Series building (typed values, aggregation, split, category order), downsampling, ticks (nice numbers; calendar steps for time), and a pixel `ChartLayout` all live in core: the plot rectangle, ticks, one shape per series or slice (polyline, area, bars, dots, pie wedge), and hover targets with their row. They are pure functions, unit- and property-tested, with no GPUI.
2. **One painter in `saveslot-app::chart`** draws a `ChartLayout` on a GPUI `canvas`: lines and areas as paths, bars as quads, all dots of a series as one path (S16: a path per point costs about 5×), slices as filled polygons, text through the window's text system. The layout is cached on (size, visible x range, data), so hover does not recompute it.
3. **SVG export writes the same `ChartLayout`** (`to_svg`, snapshot-tested), so the file matches the screen, at the size the chart is shown. PNG rasterises that SVG with `resvg` at 2× (ADR-036 §4).
4. **Scatter** is not downsampled by column (that would drop visible dots). Its points are thinned to one per occupied 2-pixel cell instead, which bounds the work by the screen as ADR-036 §6 does for maps.
5. **Time axes** plot the wall-clock time the server printed (a `timestamptz` in the session's zone), so the axis matches the grid's text. Across a daylight-saving change, the hour that repeats or is skipped is drawn as-is.

## Consequences

- GPUI Kit's chart components are not used. If they gain shared scales, scatter and time axes, the painter could be replaced; the core layout would stay the source for export.
- Hover, pan and zoom are our code: scroll zooms around the pointer, drag pans, double-click resets. Pies do not pan.
- Text width is estimated in core (an average character width) to space labels. A wide font can make labels a little tighter than planned, never overlapping by more than that estimate's error.
