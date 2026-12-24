# Query performance

## Explaining a statement

Put the caret in a statement and press **Ctrl+Alt+E** (Explain) or **Ctrl+Alt+Shift+E** (Explain Analyze). The **Plan** panel under the editor opens.

- **Explain** shows the plan the server would use, with estimates. Nothing is run.
- **Explain Analyze** runs the statement and adds real rows, loops and times.

A statement with parameters is not prompted for yet: explain it with the values written in.

## Executed and rolled back

Running an `INSERT`, `UPDATE` or `DELETE` to measure it would change your data, so SaveSlot runs it inside a transaction and rolls it back (`BEGIN` … `ROLLBACK`). If you already have a transaction open, it uses a savepoint instead, so your earlier uncommitted changes stay and stay uncommitted. The plan is marked **Executed and rolled back**. A rollback does not undo sequence values or effects outside the database.

Read-only profiles refuse Explain Analyze of a write before anything is sent. Production profiles ask first. Schema changes, `TRUNCATE`, `DROP`, transaction control and statements SaveSlot does not recognise are refused with a reason; use Explain for them. SQLite has no `EXPLAIN ANALYZE`: it shows `EXPLAIN QUERY PLAN` and says so.

### MySQL and MariaDB

Explain shows `EXPLAIN FORMAT=JSON`. Explain Analyze runs `EXPLAIN ANALYZE` on MySQL (8.0.18 or newer) and `ANALYZE FORMAT=JSON` on MariaDB.

- A write is measured only when every table it names can undo it: an InnoDB (transactional) base table, and no trigger on it while the server holds tables that cannot roll back. A view, a MyISAM table or a name SaveSlot cannot check is refused; use Explain.
- MySQL does not measure a plain single-table `INSERT`, `UPDATE` or `DELETE`: the plan says it gives none, and nothing is changed. Explain still shows their plan, except on MySQL 9, which gives no JSON plan for them either.
- A used `AUTO_INCREMENT` value is not given back by the rollback.

## Reading the plan

**Tree** lists the operations: estimated rows, actual rows, how far off the estimate was ("Off by"), loops, self time (the node without its children) and total time. Nodes that take 30% or more of the time are highlighted. Click a node for all its fields. **Advice** lists what looks wrong; click one to select its node:

- a large table read in full under a filter that keeps little (an index may help);
- estimates more than 10x off (statistics may be stale);
- a sort or hash spilling to disk;
- a nested loop over a large outer input;
- a filter that throws most rows away;
- on MySQL and MariaDB, a large result sorted because no index returns it in order (a filesort).

**Diagram** draws the tree as boxes, **Flame graph** draws width by total time. **Copy plan text** copies the server's own text; plans can contain the values you ran with, so nothing is saved unless you paste it somewhere.

## Comparing plans

Run the same statement twice (for example before and after creating an index). **Compare with previous run** lists matched, added and removed nodes with the change in rows and time.

## Saving a plan and the DistSQL link

**Save plan…** writes the server's text of the plan to a file you choose (plans can contain bound values, so it is never automatic). On CockroachDB **Copy DistSQL link** copies the link `EXPLAIN (DISTSQL)` returns; opening it shows the plan on an external site, so SaveSlot only copies it. An Explain is recorded in the history as the statement that was explained.
