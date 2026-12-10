# ADR-039: Sort and filter run where the rows are: no local/server toggle

- **Status:** Accepted (Phase 12d). Replaces the "toggle per grid" item of Phase 12 §12.4.

## Context

Phase 12 planned a toggle per grid: sort and filter on the server (default for tables) or locally (default for fully loaded query results). Building it showed that the non-default side of each grid is harmful:

- **Local on a table** could only cover the pages loaded so far, a window of a table that may hold millions of rows (keyset paging, ADR-035). A sorted or filtered window looks like the whole answer and is not.
- **Server on query results** means running the user's statement again on every sort or filter click, wrapped with `ORDER BY`/`WHERE`. A statement can have side effects that a re-run repeats: `nextval`, volatile functions, data-modifying CTEs. That breaks the rule that nothing writes without an explicit step. Restricting it to statements classified as read-only `SELECT` would help but still re-runs work the user did not ask for, and costs a full query per click.

## Decision

No toggle. Each grid sorts and filters where its rows are:

- **Tables** (data view): always on the server. Sort by header or the `ORDER BY` bar (ADR-038), the free-text filter, filter by value and quick filters all become SQL, with values as bound parameters (ADR-037), and compose with keyset paging.
- **Query results**: always on the fetched rows, with typed comparison (`saveslot-core::value::compare`). The query is never run again for a sort or filter. When a result was cut off at the row limit, the docs say that sorting and filtering cover the fetched rows only; to sort or filter the whole result, change the SQL.

## Consequences

- No mode to explain or get wrong. What a filter covers follows from the grid kind.
- A truncated result can't be sorted over all its rows from the grid; the SQL editor is the way. If that proves a common need, a later phase can add an explicit "run with this sort" action that writes the `ORDER BY` into the statement for the user to run, instead of re-running behind their back.
