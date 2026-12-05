# ADR-003: Value transport

- **Status:** Accepted (Phase 0, spikes S1–S4). Raw output: [spike-s1-s4-output.txt](spike-s1-s4-output.txt).
- Measured against PostgreSQL 18.7 and CockroachDB CCL v26.4.0 with `tokio-postgres 0.7.18`.

## Decision

1. **Read values as text** through `Client::simple_query` (PG text format for every value). Confirmed identical shape on PG and
   CRDB for int, numeric, float8, bool, text, bytea (`\x…` hex), timestamptz, interval (`iso_8601` → `P1DT2H3M4S`), jsonb,
   uuid, int[], inet. Floats round-trip (`0.1`, `1e+22`, `NaN`) with `extra_float_digits = 3`.
2. **Bounded fetches use a cursor, not stream-and-drop:** `BEGIN; DECLARE c NO SCROLL CURSOR FOR <sql>; FETCH n FROM c; CLOSE c; COMMIT`.
   Works on both servers (1000 rows of a 5M-row query: ~0.3 s PG, ~7 ms CRDB).
3. **Never drop an extended-protocol row stream to "stop early":** with `query_raw` + drop after 1000 rows, the connection was
   still unusable 5 s later on **both** servers (the server keeps streaming; the session is wedged until drained).
   Also `query_raw` returns *binary* format, so it is not a text transport anyway.
4. **Column origin:** `Client::prepare()` gives `Column::type_().oid()/name()`, `table_oid()` and `column_id()` on both servers
   (CRDB reports its own table ids). Available since `tokio-postgres 0.7.9`; we pin `0.7` and the lockfile has 0.7.18.
5. **Cancel:** `CancelToken::cancel_query(NoTls)` cancels `pg_sleep(30)` in ~0.5 s on **both** PG and CRDB (SQLSTATE `57014`).
   The CRDB fallback `CANCEL QUERY '<id>'` (id from `SHOW CLUSTER QUERIES`) also works. The session remains usable after a cancel
   (covered by `crates/saveslot-pg/tests/cancel.rs`).
6. **Session SETs** from design §6.5 (`application_name`, `DateStyle`, `IntervalStyle`, `extra_float_digits`, `bytea_output`,
   `TimeZone`) were all **accepted by CRDB**, none rejected.

## Observed differences to remember

- Simple-query rows carry **no type OIDs** (`ColumnMeta.type_oid` is 0 until a `prepare()` fills it). Plan: prepare the statement
  first for metadata, run via cursor for data.
- `ts` values are rendered in the session `TimeZone` (`+00` with `UTC`).
- `tsrange` renders as `["2024-01-01 00:00:00","2024-02-01 00:00:00")`; CRDB has no `tsrange`, so fixtures differ (`dev/fixtures/crdb/`).
- CRDB int array of 2-D input flattens differently (`{1,2}` vs PG `{{1,2},{3,4}}`) because CRDB arrays are 1-D.

## Amendment (Phase 4)

Point 2 above (cursor + `FETCH`) is superseded for the **SQL editor** by a `LIMIT n+1` subselect: CockroachDB cursors are eager and not cancellable. See [ADR-008](ADR-008-sql-editor.md).
The table data viewer still pages with `LIMIT/OFFSET`.

## Open

- S5 (TLS) was closed in Phase 1, see ADR-005.
