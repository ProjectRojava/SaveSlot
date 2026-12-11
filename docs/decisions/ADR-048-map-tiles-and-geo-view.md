# ADR-048: Map tiles are fetched by a blocking client on dedicated threads; the map follows the grid

- **Status:** Accepted (Phase 12m). Details [ADR-036](ADR-036-charts-and-maps.md) §5 and §6.

## Context

Phase 12m adds the Map view of a query result (VZ-2). ADR-036 settled the geometry parsing (`wkb` + `geo-types` in core) and the canvas, and said tiles are opt-in. Three questions were left:

- **How tiles are downloaded.** `saveslot-app` may not own an async runtime or depend on `tokio` (`check-deps.sh`), and GPUI's HTTP client is not set up in SaveSlot (GPUI leaves it empty unless the app installs one). The driver's runtime is for databases and should not learn about HTTP.
- **Which coordinates are drawn,** given rows may carry different SRIDs and tiles exist only in Web Mercator.
- **How the map and the grid share a selection.**

## Decision

1. **Tiles: `ureq` 3 on four dedicated OS threads**, with `rustls` (ring, `webpki-roots`; the same `rustls` 0.23 the driver already builds). Requests go through a channel; each answer comes back over a `futures-channel` oneshot that the GPUI executor awaits, so nothing blocks the main thread and no runtime is owned. A 15 s timeout, a 4 MB size limit, and a `User-Agent` naming only the program (`SaveSlot/<version> (map tiles)`). Answers whose bytes are not PNG, JPEG, GIF or WebP (sniffed as the value editor does) are failures. Failed tiles are not retried while the app runs. Up to 384 tiles are cached, shared by every map; evicted tiles are also dropped from GPUI's image cache.
2. **Nothing is fetched unless the user asked.** Settings `map.tiles` (off by default), `map.tile_url` (an `http(s)` XYZ template with `{z}`, `{x}`, `{y}`) and `map.tile_attribution` (drawn in the map's corner). There is no built-in tile server: the user names one, and accepts its terms. Tile URLs are never logged, since templates can carry API keys.
3. **One coordinate space per map, chosen by the first row.** EPSG:4326 (and `geography`, which PostGIS and CockroachDB send as 4326) is reprojected to Web Mercator; 3857 is drawn as is; any other SRID, or none, is drawn as plain x/y, with a note and without tiles. Rows in a different SRID from the first are left out and counted, rather than drawn in the wrong place. Latitude/longitude columns are WGS 84; values outside ±90/±180 are skipped and counted. Only EWKB is read: both servers send geometry as hex EWKB in the text protocol (ADR-003), so ADR-036's WKT path is not needed.
4. **Work is bounded by the screen.** Core lays out a view (`GeoLayout`): features whose box misses the view are culled, line and ring vertices closer than a pixel to the last kept one are dropped, and points are binned to one per occupied 2-pixel cell, always (not only while panning, as ADR-036 §6 planned; it is cheap and keeps hit testing simple). The layout is cached on (size, view, data).
5. **The map follows the grid, and a click on the map selects in the grid.** The Map view shows beside the result's own grid, not instead of it. It observes the grid's table state and highlights the rows of the selected range (first 1,000). A click on a feature selects its row in the grid (keeping the column) and scrolls to it; the highlight then comes from the grid, so there is one selection, owned by the grid.

## Consequences

- One new crate family on the app side (`ureq` and its small dependencies), and `futures-channel`. No HTTP client in core or the driver.
- Four idle threads exist from the first tile request until the app quits.
- A map in another SRID cannot have tiles; reprojecting arbitrary SRIDs would need PROJ and is out of scope.
- Hover and click work on the drawn layout, so a binned point stands for the first row in its cell.
