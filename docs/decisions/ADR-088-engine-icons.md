# ADR-088: The database engines have their own icons, drawn for SaveSlot in brand colours

- **Status:** Accepted (v0.9). Extends ADR-081 (pixel icons).

## Context

Every networked engine showed the same database cylinder, so a list of connections could only be told apart by reading it. The owner asked for icons of SaveSlot's own for each engine, in the style of the theme and in brand colours.

## Decision

1. **Original drawings, not vendor logos.** A creature or object each product is known by: elephant (PostgreSQL), cockroach (CockroachDB), feather (SQLite), dolphin (MySQL), seal (MariaDB), duck (DuckDB, added in v0.11). The logos are trademarks with rules on changing them, and redrawing them in pixels would be a change. The colours start from the brands' colours; the shapes are ours.
2. **Two drawings each.** Pixels (12 x 12 cells on the 24-unit grid) for the pixel themes and 2-unit lines, to sit beside Lucide, for the others. The icon resolver of ADR-081 picks one, so call sites do not ask about the theme.
3. **Brand colours, one shade for dark and one for light themes.** They are moved lighter or darker until they have 3:1 contrast with the page, panels, bars and tiles of every built-in theme; a test checks this. A user's theme file is not checked.
4. **A second colour is a second drawing.** GPUI paints an SVG in one colour, so MySQL's orange wave is a layer over the dolphin. Rejected: full-colour images, which would need a file per theme mode and blur between sizes.
5. **The environment keeps its own signs.** The stripe, badge and tile tint still say production, staging or dev. In the details panel only the tile takes the environment colour now; the icon keeps the brand's.
6. **A saved connection shows the server it reached last** (`ConnectionProfile::engine_reached`), because a PostgreSQL profile may reach CockroachDB. Before the first connect it shows its driver's engine, or the one its URL named.
7. **The status bar is tinted with the database's main colour** (`brand_bar`), under the environment's block and top edge, which stay as they were. The owner chose this from three drawings. The others were a solid brand block beside the environment's, and giving the brand the top edge, which would have taken the full-width red line away from production. The tint is 16 % in dark themes and 12 % in light ones, and the bar's quiet text moves three quarters of the way to the foreground colour. Without that, the tint made text harder to read in the softer themes; a test now holds it to its contrast on the plain bar, or 4.5:1.

## Consequences

- A new engine needs a line and a pixel drawing and an entry in `engine_icon.rs`; a test fails until it has them. No UI code branches on the engine (ADR-017).
- PostgreSQL, SQLite and MySQL are all bluish, as their brands are. The shape, not the colour, tells them apart, also in the status bar.
- The coloured signs in the status bar (the connection dot, the TLS icon) lose a little contrast to the tint. They are always beside a word that says the same.
