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

- [x] `Value<'a>` per roadmap §6.3; `TypeCategory` from the dialect's type catalog (PG `typcategory`, CRDB equivalent, SQLite storage class). Unknown and extension types stay `Other(&str)`.
- [x] Per-dialect parsers for the text formats the session settings fix (design §6.5): booleans, integers, numeric, floats (incl. `NaN`, `Infinity`), bytea hex, uuid, date/time/timestamp(tz) ISO, interval (chosen IntervalStyle), json/jsonb, arrays (PG array literal grammar, nested and quoted elements), ranges, inet/cidr, geometry (EWKB hex).
- [ ] ~~Visible-window cache in the grid~~ → moved to [12d](phase-12d-sort-and-filter.md), its first consumer (nothing reads typed values yet, so a cache here would be unused code).
- [x] Benchmark: parse cost at 100k × 30.

## Tests

- Unit and property tests for every parser; UTF-8 boundary safety for array and text parsers.
- Integration: fetch 10k random values per type from PG and CRDB; `format(parse(text)) == text`.

## Acceptance

Criterion 8: typed-value round-trip property tests pass for every type on PG and CRDB.

## Implementation notes

- `saveslot-core::value` (re-exported as a module, not globbed): `TypeCategory::of_column(dialect, column)` from the type OID (PG and CRDB share built-in OIDs), the type name for extension types (`geometry`, `geography`), or SQLite's declared affinity; `parse(category, text) -> Value` never fails (unrecognised text is `Value::Other`). Submodules: `category`, `scalar`, `array` (arrays and ranges), `interval`.
- Both PostgreSQL spellings are accepted where the output function and the `::text` cast differ (`t`/`true`, `10.0.0.1`/`10.0.0.1/32`): query results carry the first, table pages the second.
- `Value` additions to roadmap §6.3: `TimeTz`, `Infinity`/`NegInfinity` (date/timestamp `±infinity`), `Inet`, `Range`. Geometry keeps the EWKB bytes and SRID only; shapes are decoded in 12m (ADR-036). Numerics follow ADR-034 (`Decimal`, else exact text, incl. CockroachDB's `1E-9` exponent form).
- `canonical_text` (behind the `testing` feature) prints a value as the server's output function would; it exists to prove the parsers lossless. What it had to learn from real output: PostgreSQL's float digits never use a halfway decimal and round ties to even (Rust's shortest form does neither); CockroachDB formats floats with Go's `%g` (exponent form from 1e6, not 1e15) and decimals as GDA scientific strings.
- Tests: unit tests per parser, property tests (`value/props.rs`: no panics on any text, generated values round-trip for every type), and the conformance test `typed_values.rs`: 10,000 random server values per type (43 kinds incl. arrays, ranges, `±infinity`, BC dates, `NaN`, CockroachDB geometry) in `UTC` and `Asia/Kolkata` (offsets with seconds before 1906), on PG 18 and CRDB v26.4, three runs; plus SQLite by declared affinity.
- Benchmark (`tests/value_parse_cost.rs`, ignored): 100k × 30 cells of ten kinds parse in ≈ 114 ms (38 ns per cell, release, this dev machine).
- Known gaps: `24:00:00` (valid PG `time`) stays text (no `NaiveTime`); years beyond chrono's 262143 stay text; SQLite REAL text is checked to parse but not to print back (SQLite's digits vary by version); PostGIS output is not covered (no PostGIS in dev/CI, see 12m). New dependencies: `chrono` and `rust_decimal` in `saveslot-core`.
