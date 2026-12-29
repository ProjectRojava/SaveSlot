# Phase 22e: Server figures

| | |
|---|---|
| **Status** | Draft, for later (see the [parent](phase-22-real-servers.md)) |
| **Parent** | [Phase 22](phase-22-real-servers.md) |
| **Depends on** | 22a (ADR on reading figures on a timer, S34) |
| **Unblocks** | 22f |
| **Size** | L |
| **Feature IDs** | AD-8 (data) |

## Goal

SaveSlot can read a server's vital figures at a steady pace, turn them into rates, and keep a week of them on this computer. It costs the server next to nothing and never shows a figure as more certain than it is. No screen yet: that is 22f.

## The figures

The list to start from. S34 decides the final one, and a figure without a dependable source on an engine is left out there.

| Figure | Kind | PostgreSQL | CockroachDB | MySQL, MariaDB |
|---|---|---|---|---|
| **Connections**, of the most allowed | level | `pg_stat_activity`, `max_connections` | `SHOW CLUSTER SESSIONS` (no limit shown) | `Threads_connected`, `max_connections` |
| **Running statements** | level | sessions in state `active` | active sessions | `Threads_running` |
| **Throughput** | rate | *Transactions per second*: `xact_commit + xact_rollback` | *Statements per second*, if S34 finds a source | *Statements per second*: `Questions` |
| **Waiting for a lock** | level | `wait_event_type = 'Lock'` | waiting transactions, if S34 finds a source | `Innodb_row_lock_current_waits` |
| **Longest running statement** | level | `pg_stat_activity` | sessions | `PROCESSLIST` |
| **Reads served from memory** | share | `blks_hit`, `blks_read` | — | `Innodb_buffer_pool_read_requests`, `…_reads` |
| **Rolled-back transactions** | share | `xact_rollback` | — | — (`Com_commit` leaves out autocommitted statements, so the share would be wrong) |
| **Deadlocks** | rate | `deadlocks` | — | where the server counts them |
| **Written to temporary files** | rate | `temp_bytes` | — | `Created_tmp_disk_tables` |
| **Behind the primary** | level | on a replica: age of the last replayed transaction; on a primary: `pg_stat_replication` | — | replica status |
| **Size of this database** | level, every 5 min | `pg_database_size` | — | — |

- **PostgreSQL has no count of statements** without the `pg_stat_statements` extension, so its throughput is *transactions*, and the label says so. SaveSlot does not present one as the other.
- Figures of PostgreSQL's `pg_stat_database` are added up over all databases, since an overview is about the server.
- *Behind the primary* on a primary is one line per replica, named as the server names it.
- SaveSlot's own sessions are counted. They are real, and the tooltip says how many there are.

## Work

### Model (`saveslot-model`, pure)

- [ ] `Figure` (an enum), `Reading { at, uptime, values }` as the driver returns it, and `Sample { at, value }` as it is shown.
- [ ] **Rates** come from two readings: difference over time. The result is a *gap*, never a zero or a spike, when the counter went down, the server restarted, the statistics were reset, or the time between readings is more than three times the interval (sleep, pause).
- [ ] Time comes from this computer's steady clock, not from the server's or from the clock on the wall, which can jump. The wall clock only labels the charts and the stored minutes.
- [ ] A share (reads from memory) is a gap when nothing was read.
- [ ] `Series`: the last hour in full and older values as one-minute minimum, average and maximum. Fixed size.
- [ ] **Attention** rules, few and fixed: connections at 80 % and 95 % of the most allowed; anyone waiting for a lock for 30 s; a statement running for 5 min; a replica 30 s behind. No other figure is judged, because what is normal differs by server.

### Reading (`saveslot-pg`, `saveslot-mysql`)

- [ ] `SessionHandle::read_figures()`: **one round trip**, one read-only statement (on MySQL and MariaDB as few as S34 allows), with a time limit of 5 s of its own.
- [ ] Results are `AdminRead`-like: what the role may not see sets `needs` **for each figure**. On PostgreSQL a role without `pg_read_all_stats` sees no state for other users' sessions, so *Running statements* and *Waiting for a lock* are marked incomplete, not shown as low.
- [ ] A capability `SERVER_FIGURES`, not set for SQLite, DuckDB or DDL folders.

### The sampler (`saveslot-app`)

- [ ] One per data source, on a **session of its own**, opened with the overview and closed with it. Two overviews of one server share it.
- [ ] Every 10 s at first; 5 s, 30 s and 60 s can be chosen and are remembered per connection.
- [ ] **Reads never overlap.** If one is still running when the next is due, that one is skipped.
- [ ] **It backs off:** three reads in a row over 1 s set the pace to 60 s, and the overview says so.
- [ ] **It stops** when the overview is closed, on Pause, on disconnect, and after 30 minutes without any key or mouse input in SaveSlot. Then it says why and offers **Resume**. An overview behind another tab goes on reading, because a chart with holes would be of no use.
- [ ] **Serverless databases:** reading keeps them awake, and some are billed for it. On hosts known to be serverless (list from S34) the overview starts paused and explains why.
- [ ] After three failures in a row it stops and shows the error. It never signs in again and again: that could lock an account.
- [ ] Reads are listed as background work under the last actions (ADR-080), one line per overview and not one per read.

### History on this computer (`saveslot-store`)

- [ ] A table in `saveslot.db`: connection, database, figure, replica name (if any), minute, minimum, average, maximum. **Apart from a replica's name, numbers only:** no statement text, no user names, no addresses.
- [ ] Written once a minute in one transaction, kept for 7 days, removed with the connection. About 110,000 small rows for one server watched all week; S34 measures the size.
- [ ] Settings → Data: *Keep server figures* (on; 7 days) and **Clear**.
- [ ] The database's format number and `needs` go up (ADR-096).

## Tests

- **Property tests** for rates: any series of counters, with restarts, resets, sleeps and clock changes, never gives a negative or infinite rate, and never a value across a gap.
- **Conformance:** each figure moves when it should on every engine: open connections, hold a lock, run a long statement, roll back.
- **Rights:** the same as an ordinary role, checked against S34's table.
- **Sampler** with a controlled clock: no overlap, backing off, stopping after 30 minutes, one session for two overviews, no session left after closing.
- **Cost:** a benchmark on 500 connections stays within S34's budget.

## Acceptance

An hour of reading a busy server on each engine stays within the budget and leaves no session behind. Restarting the server during that hour gives a gap and no false value.

## Risks

- **`pg_database_size` is slow with many files:** every 5 minutes only, and dropped for a server where it takes over 1 s.
- **Connection poolers** (PgBouncer): the figures are the server's, not the pooler's. The documentation says so.
- **An Aurora or Cloud SQL server hides some views:** handled as a missing right.

## Docs

The ADR on reading figures on a timer (amends ADR-055), S34's results, CHANGELOG.
