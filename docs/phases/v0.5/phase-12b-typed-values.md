# Phase 12b: Typed values

| | |
|---|---|
| **Parent** | [Phase 12](phase-12-grid-pro.md) §12.2 |
| **Depends on** | 12a (ADR-034) |
| **Unblocks** | 12d, 12f, 12g, 12i, 12l, 12m |
| **Size** | L |

## Goal

A typed layer behind the text cells (roadmap §6.3): text stays the source of truth, typed values are parsed on demand. Pure logic in `saveslot-core::value`.

## Work

- [ ] `Value<'a>` per roadmap §6.3; `TypeCategory` from the dialect's type catalog (PG `typcategory`, CRDB equivalent, SQLite storage class). Unknown and extension types stay `Other(&str)`.
- [ ] Per-dialect parsers for the text formats the session settings fix (design §6.5): booleans, integers, numeric, floats (incl. `NaN`, `Infinity`), bytea hex, uuid, date/time/timestamp(tz) ISO, interval (chosen IntervalStyle), json/jsonb, arrays (PG array literal grammar, nested and quoted elements), ranges, inet/cidr, geometry (EWKB hex).
- [ ] Visible-window cache in the grid: typed values for rows in view, keyed by (row, col), evicted with pages.
- [ ] Benchmark: parse cost at 100k × 30.

## Tests

- Unit and property tests for every parser; UTF-8 boundary safety for array and text parsers.
- Integration: fetch 10k random values per type from PG and CRDB; `format(parse(text)) == text`.

## Acceptance

Criterion 8: typed-value round-trip property tests pass for every type on PG and CRDB.
