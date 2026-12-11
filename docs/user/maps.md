# Maps

A query result with a location can be shown on a map. Click **Map** in the result's footer (next to **Chart**). The button is there when the result has a `geometry` or `geography` column, or at least two numeric columns that could be latitude and longitude. The map opens beside the result's grid; click **Grid** (or another view) to close it.

## What is drawn

- **Geometry and geography columns** (PostGIS on PostgreSQL, and CockroachDB's built-in spatial types): points, lines and polygons, including multi-part geometries and geometry collections. Polygon holes stay empty. Heights (Z) and measures (M) are ignored.
- **Latitude and longitude columns:** choose **Latitude and longitude columns** under **Location**, then pick the two columns. Values are degrees on WGS 84, as GPS gives them. SaveSlot picks columns named `lat`/`latitude` and `lon`/`lng`/`long`/`longitude` by itself.

When there are several geometry columns, pick one under **Location**.

**Coordinate systems.** Data in EPSG:4326 (longitude/latitude, which is also what `geography` uses) is shown in Web Mercator, as on web maps; EPSG:3857 is shown as stored. Any other SRID, or none, is drawn as plain x/y coordinates, without map tiles; the footer names the SRID. A map uses the first row's SRID: rows in another SRID are left out, and the footer counts them.

The footer also counts rows with no usable location (NULL, unreadable, or a latitude or longitude out of range) and empty geometries such as `POINT EMPTY`. When the result was cut off at the row limit, the map shows only the rows fetched.

## Moving around and selecting

- Scroll to zoom around the pointer, drag to pan, and double-click (or **Fit to data**) to see everything again.
- Hover a feature to see its row number and the row's first few other values.
- **Click a feature to select its row in the grid**; the grid scrolls to it.
- **Rows selected in the grid are highlighted on the map** (up to the first 1,000 of a large selection).

Large results stay fast: features off screen are skipped, lines are simplified to the pixel, and points that fall on the same spot on screen are drawn once.

## Map tiles (off by default)

By default the map draws your data on a plain background and **SaveSlot makes no network request** for it. You can put a background map (streets, satellite, …) under data in EPSG:4326 or 3857 by turning on tiles in **Settings → Data**:

| Setting | What it does |
|---|---|
| Map tiles under geometry | Off by default. On: the map downloads tile images from the server below. |
| Map tile URL template | an XYZ ("slippy map") URL with `{z}`, `{x}` and `{y}`, for example `https://tiles.example.org/{z}/{x}/{y}.png`. It must start with `https://` or `http://`. |
| Map tile attribution | the credit the tile provider asks for, shown in the map's corner. |

SaveSlot ships no tile server: you choose one and must follow its terms of use (many public servers forbid heavy or commercial use, or require an API key in the URL).

**Privacy.** With tiles on, the tile server receives a request for every map area you look at, along with your IP address. That tells it roughly where your data is, even though no row data is sent. Requests name SaveSlot and its version as the client, and nothing else about you. Leave tiles off for sensitive data, or use a tile server you run yourself. Tiles are kept in memory only while SaveSlot runs, and tile URLs are not written to the log (templates can contain API keys).
