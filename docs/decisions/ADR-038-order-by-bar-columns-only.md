# ADR-038: The data view's ORDER BY bar takes columns only

- **Status:** Accepted (Phase 12d). Follows from ADR-035 (keyset paging).

## Context

Phase 12d adds an `ORDER BY` bar beside the filter bar, with the same completion and diagnostics (`saveslot-lang::FilterContext`, `Clause::OrderBy`). The filter bar takes free SQL text because a `WHERE` condition only narrows the rows. The sort is different: the paged grid carries it as `(column, Dir)` pairs, and keyset paging builds its seek condition from those columns plus the row key (ADR-035). An arbitrary expression (`lower(email)`, `a + b`, `NULLS FIRST`) has no column to seek on, would need its value read back from every page boundary row, and changes where NULLs sort, which the keyset builder derives from the dialect per column.

## Decision

The bar's text is parsed on the client (`saveslot-core::order_text::parse_order`) into `(column, Dir)` pairs: a comma-separated list of the table's columns, each optionally followed by `ASC` or `DESC`. Unquoted names match exactly or, failing that, case-insensitively when exactly one column matches; quoted names match exactly. Anything else (function calls, operators, numbers, `NULLS FIRST/LAST`) is refused with a message under the bar, and the sort does not change. Header clicks write the current order back as text (`format_order`), quoting names only where needed.

## Consequences

- Sorting by an expression stays a job for the SQL editor. The refusal message says what is accepted.
- The sort never reaches the server as user text, so the bar adds no new SQL surface: identifiers are quoted by the page builders as before.
- If keyset paging ever learns expression keys, this parser is the one place to widen.
