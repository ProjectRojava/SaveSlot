# Charts

Any query result in a console can be shown as a chart. Click **Chart** in the result's footer, next to the Grid, Transposed, Record, Text and Tree buttons. Click **Grid** (or another view) to go back. The chart and its settings stay with the result, so opening **Chart** again shows it as you left it.

## Choosing what to plot

The panel on the left holds the settings. SaveSlot starts with a guess: the first date or time column (otherwise the first text column) on the x axis and the first numeric column as the value.

- **Chart type:** line, area, bar, scatter or pie.
- **X axis:** a column, or **Row number**. A date or timestamp column on a line, area or scatter chart gives a time axis, with points placed by time; a numeric column places points by value. Bars and pies always treat x values as labels, one bar or slice per value.
- **Values:** tick one or more numeric columns. Each ticked column is one series, with its own colour in the legend above the plot.
- **Split into series by:** a column whose values split each value column into one series per value, for example `amount` per `region`. Up to 24 series are drawn; the footer says how many more were left out.
- **Combine rows with the same x:** *None* draws one point per row. *Sum*, *Average*, *Count*, *Min* and *Max* combine the rows that share an x value (and series). *Count* also works with no value column ticked, to count rows, and with columns of any type, counting their non-NULL values.
- **Order of categories:** for bars, pies and text x values: as in the result, by x (in value order, so `2` comes before `10`), or by value. Numeric and time axes are always in x order.

A pie draws the first value column. Zero and negative values are left out, and slices after the eleventh are added up into one **Other** slice. Sorting by value, largest first, usually reads best.

Rows whose x or value is NULL, or not a number (`NaN`, infinity), are not drawn; the footer counts them. When the result was cut off at the row limit, the chart shows only the rows fetched.

## Reading and moving around

- Hover a point, bar or slice to see its series, x, value and the result row it came from. A point that combines several rows shows the first of them.
- Scroll over the plot to zoom the x axis around the pointer, drag to pan, and double-click (or **Reset zoom**) to see everything again.
- Large results stay fast: each series is reduced to at most a couple of points per pixel column (keeping each column's first, lowest, highest and last value), so peaks are never lost. Scatter plots keep one dot per occupied spot on screen.

## Exporting

**PNG** and **SVG** save the chart as shown: the same size, zoom and colours, with the legend on top. PNG files are rendered at twice the screen size for sharp text. Nothing is sent anywhere; the file is written where you choose.

## Notes

- Values are drawn as floating-point numbers, so a chart cannot show differences smaller than about 15 significant digits. The grid and the aggregates line still show exact values.
- Dates and times are placed by the clock time shown in the grid (a `timestamptz` in the session's time zone). Around a daylight-saving change, the hour that repeats or is skipped is drawn as-is.
- Charts are available for console results. Table tabs don't have them yet.
