# ADR-053: Data search runs one parameterised, bounded query per table over a pool of fresh sessions

- **Status:** Accepted (Phase 13i).

## Context

NAV-4 finds a value in any table and opens the matching rows. A database may have hundreds of tables, each with any mix of column types, on three engines with different string functions. The search must never put the user's text in the SQL, must not hold sessions after it ends, and must stop at once when cancelled.

## Decision

1. **Queries are built in core, one per table.** `saveslot-core::data_search::search_query` chooses the columns from the table description:
   - text columns always;
   - numeric, uuid and JSON columns only when asked;
   - on SQLite, also columns without a declared type, which may hold text;
   - never hidden columns.

   It ORs one condition per column, and returns `None` for a table with nothing to search.
2. **One parameter.** The text, or its `LIKE` pattern with `\`, `%` and `_` escaped, is bound as `$1`. A server refuses a value for a placeholder the statement does not use, so every form uses only `$1`:

   | | PostgreSQL / CockroachDB | SQLite |
   |---|---|---|
   | contains | `c::text ILIKE $1::text` (`LIKE` when case matters) | `CAST(c AS TEXT) LIKE $1 ESCAPE '\'`; case matters: `instr(…, $1) > 0` |
   | exact | `lower(c::text) = lower($1::text)` (`c::text = $1::text`) | `… = $1 COLLATE NOCASE` (`= $1`) |
   | regex | `c::text ~* $1::text` (`~`) | refused |

   SQLite's `LIKE` and `NOCASE` fold ASCII letters only, which the user doc says. The phase plan's "`LIKE` with `COLLATE NOCASE`" became `LIKE` for contains (already case-insensitive in SQLite) and `COLLATE NOCASE` for exact.
3. **Bounded reads.** Each query is `SELECT * FROM t WHERE … LIMIT n + 1`. The extra row tells the window that there are more. No cursors (ADR-008).
4. **Scope:**
   - Tables, partitioned tables and materialized views are searched.
   - Partitions are searched through their parent, never twice.
   - Views are skipped: they may be expensive, and they show rows their tables already hold.
   - The scope is the window's connection and the schemas and table-name patterns chosen. Searching several connections at once, which the phase plan mentions, is left out, as for copy (13f): a window holds one connection.
5. **Parallel workers over fresh sessions.** `saveslot-pg::search::search_tables` takes a list of sessions and runs one worker per session over a shared queue of tables. Each worker describes the table, builds its query and runs it. The window opens as many sessions as there are tables, up to the **Sessions per connection** setting, and closes them when the search ends. They are fresh sessions on the profile, so the profile's statement timeout applies to each table. A table that times out or fails becomes an error entry, and the search goes on.
6. **Cancel.** `cancel_search` sets a flag that workers check before each table and after each query, so no new table starts. It then runs `cancel_until_idle` on every session at once. Results found so far stay.
7. **Opening a hit.** A hit carries its table description. The row is opened with `ValueFilter`s on its key (primary key or not-null unique key), or on every searched column when the result lacks the key (CockroachDB's hidden `rowid` is not in `SELECT *`). A NULL becomes `IS NULL`. The workspace opens or focuses the table tab, as foreign-key navigation does. The search view stays alive in the workspace, so reopening the window shows the same results.

## Consequences

- A search reads at most `n + 1` rows per table, but the server may still scan whole tables. On large tables without a fitting index this is the cost of the feature. The statement timeout and Cancel bound it.
- Describing every table is the main cost on CockroachDB (criterion 6: 15.5 s for 500 tables, against 0.6 s on PostgreSQL).

## Measurements

Criterion 6 (`saveslot-conformance/tests/data_search_perf.rs`, ignored; Linux on WSL2, release build, 4 sessions, 500 tables of 200 rows, an email in every 50th table):

| Engine | Search | Cancel after a quarter |
|---|---|---|
| SQLite | 1.1 s, 10 tables with hits | stopped in < 1 ms, sessions idle |
| PostgreSQL | 0.6 s, 10 tables with hits | stopped in 2.7 ms, sessions idle |
| CockroachDB | 15.5 s, 10 tables with hits | stopped in 1.2 ms, sessions idle |
