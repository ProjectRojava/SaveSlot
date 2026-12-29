# Load more rows of a query result

- **Status:** Approach and behaviour approved 2026-12-29 (*Load more*, no page numbers). Items marked **(call)** were settled while writing this up.
- **Target:** v0.11. Features of v0.10 are frozen (`docs/phases/v0.10/phase-18-release.md`).

## Why

A console result stops at the row limit (1,000 by default). To see more, the user opens Run options, raises the limit and runs the console again, which replaces the results. Looking a little further should take one click, in the same result.

## What the user sees

The footer of a result that was cut off:

```
1,000 rows  ·  727 ms  ·  ⚠ More rows exist  [Load 1,000 more]  [Export all…]
```

- **Load 1,000 more** runs that one statement again with a higher limit and replaces the rows together: 1,000, then 2,000, then 3,000. The step is the console's *Rows to fetch*. The button's tooltip says that the query runs again.
- Sort, value filters, column widths, scroll position, the result's name and pin, and the chart and map all stay. The cell selection is cleared, because positions can name other rows.
- Transposed, Record, Text and Tree show the new rows too **(call)**.
- While it loads, the current rows stay on screen, the footer says "Loading more rows…", and Esc or Cancel stops it.
- If it fails or is cancelled, the current rows stay. The Output panel says why.

## Rules

- Only on a click. Never on scroll, sort or filter (ADR-039 stands).
- Only for statements that read, as `classify_statement` decides. A function that writes, called from a `SELECT`, cannot be detected; hence the click and the tooltip.
- Unavailable, with the reason shown, while the result has unapplied edits, while anything runs in the console, or when the console has moved to another database than the result's **(call)**.
- Edits made while rows load win: the loaded rows are dropped and Output says so **(call)**.
- If the query now returns other columns (names or origins), the rows are not replaced and the user is asked to run it again **(call)**.
- At most 100,000 rows, the maximum the row limit setting already allows **(call, instead of measuring a new one)**. There the footer offers only Export.
- It uses the console's session and any transaction open on it. It never opens or ends one.
- Each load is recorded in the query history and Output, like any statement.
- Applying edits runs the query again; that re-run keeps the rows loaded so far instead of falling back to the first 1,000 **(call)**.

## Limits

- Without `ORDER BY`, rows may move between loads. Each load is one consistent result, with no gaps or repeats inside it.
- Each load fetches the earlier rows again.
- Not offered for statements run with parameters or as a dry run **(call)**: the values are deliberately not kept with a result, and a dry run's changes are gone. These keep today's message about Run options.

## Approaches

| Approach | Trade-off |
|---|---|
| **Run again with a higher limit (chosen)** | One consistent result; sort, filter, charts and edits cover all loaded rows; no driver changes. Fetches earlier rows again. |
| Next/previous pages with `OFFSET` | Little memory. Without a total order pages repeat or miss rows, and sort and filter cover one page. |
| Keep the query open and read on | Cheapest reads. Holds a connection and transaction open, and ADR-008 rejected cursors because CockroachDB runs them eagerly and cannot cancel them. |

## Non-goals

Page numbers, infinite scroll, a total row count, sorting on the server, changes to table tabs.

## Left to the builder

Layout inside the footer when the window is narrow, within the design system.
