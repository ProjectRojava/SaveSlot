# ADR-075: Query plans

- **Status:** Accepted (Phase 15a); implemented by 15j to 15l.

## Decision

1. **One plan model** for every engine: `Plan { engine, analyzed, planning_time, execution_time, root }` and `PlanNode { op, relation, index, est_rows, actual_rows, loops, est_cost, actual_time, buffers, children, extra }`. Anything a parser does not know goes to `extra` (a map of text), never to an error; a plan that does not parse is kept as raw text.
2. **Pure code in `saveslot-core::plan`:** parsers per engine (PostgreSQL JSON, CockroachDB text, SQLite rows), derived values (self time, misestimate ratio), advice rules and node matching. No new crate: the code is small, has no dependencies beyond `serde_json`, and `saveslot-core` already holds the other pure planning code. The plan tab and its views are in `saveslot-app`.
3. **Safe `EXPLAIN ANALYZE`** is decided in `saveslot-core` from the guard class and the console's transaction state:
   - A statement the guard classes as a read is explained as it is.
   - A write outside a transaction runs as `BEGIN; EXPLAIN ANALYZE …; ROLLBACK`.
   - A write inside the user's open transaction runs between `SAVEPOINT` and `ROLLBACK TO SAVEPOINT` followed by `RELEASE`, so their earlier work stays and stays uncommitted. It needs `Capabilities::SAVEPOINTS`; without it the request is refused.
   - Refused, with the reason: engines without `EXPLAIN ANALYZE` (SQLite explains with `EXPLAIN QUERY PLAN` instead), transaction control, DDL, and statements the guard cannot classify.
   - Read-only profiles refuse a write before `BEGIN`. Production profiles confirm like any write. Plain `EXPLAIN` is a read.
   - The label reads "Executed and rolled back" and says what a rollback does not undo: sequence values, and effects outside the database (triggers calling out, `dblink`, `NOTIFY` is undone).
   - A lost connection before `ROLLBACK` changes nothing: the server rolls back.
4. **Plans stay in memory** with the console and are written only by an explicit export, because a plan can contain bound parameter values.
5. **New `Capabilities` flags:** `EXPLAIN_ANALYZE` and `DISTSQL_PLAN`; the UI branches on them (ADR-017).
6. **Plan diagrams** use a tree layout inside the plan code, not `saveslot-diagram`: a plan is a tree and the ER layout assumes a general graph with cycles. DistSQL graphs, which are not trees, get their own small layered placement when 15l needs it.

## Consequences

`EXPLAIN ANALYZE` of a statement with side effects outside the transaction still has them; the label says so. Plan formats change between server majors, so parsers are tolerant and the corpus grows with each new major.

## MySQL and MariaDB (16j)

- **Three plan shapes** are read: the `query_block` JSON of MySQL 8 and MariaDB, the `query_plan` JSON of MySQL 9, and the `->` tree of MySQL's `EXPLAIN ANALYZE` (MySQL has no JSON form for measured plans before 8.3). Fixtures captured from MySQL 8.0, 8.4 and 9 and MariaDB 10.11 and 11.8 are in `crates/saveslot-core/src/plan/fixtures/`.
- **A measured write needs a transaction that can undo it.** MyISAM and other engines keep changes through `ROLLBACK`, so SaveSlot first asks the server about every table the statement names (`transactional_check_sql`): a transactional base table, and no trigger on it while the server has user tables that are not transactional. Anything it cannot establish counts as no. The cost: a write through a view, or on a table with a trigger on a server with MyISAM tables, cannot be measured.
- MySQL below 8.0.18 has no `EXPLAIN ANALYZE` and is refused before anything runs.
