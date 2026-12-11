# Phase 12a: Spikes and decisions

| | |
|---|---|
| **Parent** | [Phase 12](phase-12-grid-pro.md) §12.1 |
| **Depends on** | Phase 11 |
| **Unblocks** | 12b (decimal ADR), 12c (keyset ADR), 12l (S15), 12m (S16) |
| **Size** | M |

## Goal

Settle the decisions the rest of Phase 12 builds on: how charts and maps are drawn, which crates parse geometry and decimals, and how keyset paging builds its queries. No product code ships here.

## Work

- [x] **Spike S15: charts.** Check GPUI Kit's chart components for line, bar, area, scatter and pie charts, 100k points, hover tooltips, date axis formatting, and SVG/PNG export. Record each as works / needs upstream / missing in `docs/decisions/spikes.md`. Gaps → plan a SaveSlot canvas element (`saveslot-app::chart`) drawn with GPUI paths.
- [x] **Spike S16: map rendering.** Plain coordinate plot on a GPUI canvas (default); optional slippy-map tiles (XYZ URL template, off by default). Check WKB/EWKB/WKT parsing with `geo` plus `wkb`/`wkt` (versions, licences, dependency weight, whether parsing can live in `saveslot-core`). Reprojection only for EPSG:4326 ↔ 3857.
- [x] **ADR-034: decimal type.** `rust_decimal` (28 digits) for typed views, `BigInt(&str)` fallback beyond range; never round in a write path.
- [x] **ADR-035: keyset paging.** Query shape (`WHERE (k1, k2) > ($1, $2) ORDER BY k1, k2 LIMIT n`), identity appended as tiebreaker, NULL handling per dialect, backward and jump-to-end via reversed order, OFFSET fallback for far jumps, and where it lives (`saveslot-core` builder, driver executes).
- [x] Update CLAUDE.md "next free ADR" and the crate dependency notes for any new crate or dependency rule.

## Acceptance

1. A spike table lists each chart and map requirement as works / needs upstream / missing, with evidence.
2. The chart and map rendering path is decided and written down.
3. ADR-034 to ADR-036 are written; CLAUDE.md updated.

## Definition of done

12b, 12c, 12l and 12m can start without open architecture questions.

## Implementation notes

- Spike results: `docs/decisions/spikes.md` (S15, S16); harnesses in `spikes/chart` and `spikes/geo` (outside the workspace).
- [ADR-034](../../decisions/ADR-034-decimal-type.md) decimal type, [ADR-035](../../decisions/ADR-035-keyset-paging.md) keyset paging, [ADR-036](../../decisions/ADR-036-charts-and-maps.md) charts and maps (the rendering decision, added because S15/S16 changed the plan).
- No dependency was added to the workspace: `rust_decimal`, `wkb`, `geo-types` and `resvg` are added by 12b, 12m and 12l when used. CLAUDE.md's crate rules are unchanged.
- Open for later subphases: a PostGIS service for 12m's fixture (CI and dev use plain `postgres:18`); every spike number is headless CPU timing on one Linux machine, to be re-measured in a real window in 12l/12m.
