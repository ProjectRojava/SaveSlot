# ADR-034: Typed `numeric` values use `rust_decimal`, with exact text beyond its range

- **Status:** Accepted (Phase 12a). Builds on ADR-003 (values travel as text).

## Context

Phase 12 adds a typed layer behind the text cells (roadmap §6.3) for local sort and filter, the aggregate panel, charts and display formats. `numeric`/`decimal` is the hard case: PostgreSQL allows up to 131,072 digits before the point and 16,383 after, plus `NaN`, `Infinity` and `-Infinity` (PG 14+); CockroachDB's `DECIMAL` is arbitrary precision with `NaN` and `Infinity`; SQLite has no decimal type (declared `NUMERIC` columns store integers or REAL). Acceptance criterion 2 of Phase 12 requires the aggregate panel to match the server's `sum()` and `avg()` **exactly** over 100k `numeric` cells, so `f64` is out.

Options:

1. **`f64`.** Fast, but rounds beyond 15–17 significant digits. Unacceptable for money and for the exactness criterion.
2. **Arbitrary precision (`bigdecimal`, `dashu`).** Exact for every value, but heap-allocating per cell and several times slower to compare and sum; parsing 100k × 30 cells is a Phase 12 risk already.
3. **`rust_decimal`** (96-bit mantissa, scale 0–28, `Copy`, no allocation). Covers practically all real-world money, quantities and measurements; GPUI Kit's plot layer already accepts it as a `PlotValue` (`gpui-base`'s optional `decimal` feature), so charts can take it without conversion.

## Decision

1. **`rust_decimal` is the typed form of `numeric`.** `saveslot-core` depends on it (`default-features = false`, `std`), the same 1.x line `gpui-base` uses so the build has one copy. `Value::Decimal(Decimal)` comes from `Decimal::from_str_exact` on the cell text, which fails instead of rounding.
2. **Anything `rust_decimal` cannot hold exactly stays exact text**: `Value::BigInt(&str)` (roadmap name, kept) carries the original cell text for values beyond 28 digits of scale or the 96-bit mantissa, and for `NaN`, `Infinity`, `-Infinity`. It compares by a text algorithm (sign, then integer-digit count, then digits, then fraction), with `NaN` greater than everything as PostgreSQL orders it. It is never converted to `f64` or `Decimal` silently.
3. **Never round in a write path.** The typed value is a *view*: editors, Copy as SQL and every apply path write the original cell text (or the text the user typed), never `Decimal::to_string()` of a parsed value. Display formats (grouping, fixed decimals) are applied to the shown string only, and say so when they hide digits.
4. **Aggregates are exact or absent.** `sum` uses checked addition; `avg` divides the exact sum and rounds to the precision the engine uses, so the shown figure matches the server's text: PostgreSQL's division scale rule (`select_div_scale`, at least 16 significant digits: `avg(1,2,2)` = `1.6666666666666667`), CockroachDB's 20 significant digits (`1.6666666666666666667`), both checked on PG 18 and CRDB v26.4. SQLite has no decimal `avg`; its `avg()` is a float and is matched as `f64`. The rule comes from `Capabilities`/`Dialect`, not from `EngineKind` in the UI (ADR-017). If any cell is `BigInt` text or an operation overflows, the panel shows the aggregate as unavailable with the reason ("value too large to compute exactly here") rather than an approximate number. `min`/`max`/`count`/`distinct` always work (they only compare).
5. **Floats stay `f64`.** `real`/`double precision` and SQLite REAL parse to `Value::Float`; with `extra_float_digits = 3` (design §6.5) the text round-trips. Integer types parse to `Value::Int(i64)`; PG `numeric` with scale 0 is still `numeric`, not `Int`.

## Consequences

- One new dependency in `saveslot-core` (pure, no I/O). Charts can plot `Decimal` directly when `gpui-base`'s `decimal` feature is enabled in 12l.
- Values beyond `Decimal` sort and filter correctly but slower; aggregates over them are refused, not wrong. If users hit this in practice, an arbitrary-precision fallback for `sum`/`avg` can be added later without changing `Value`.
- The `avg` precision rules are engine details SaveSlot has to copy; 12f's integration test compares against the server on PG and CockroachDB so a change in either shows up. If they hold more than 28 digits, `avg` falls under point 4's "unavailable" rule.
