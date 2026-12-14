# Phase 15k: Explain in the console and safe EXPLAIN ANALYZE

| | |
|---|---|
| **Parent** | [Phase 15](phase-15-insight.md) §15.7, §15.8 |
| **Depends on** | 15j |
| **Unblocks** | 15l, 15o |
| **Size** | L |

## Goal

Explain any statement from the console and see the plan as a readable tree with advice. Analysing a write shows real numbers and never changes data (RUN-10, VZ-3 tree, VZ-5).

## Work

- [ ] **Actions:** **Explain** and **Explain Analyze** on the statement at the caret or the selection (`actions.rs`, `keymap.rs`, toolbar). Parameters are prompted and bound as for a normal run.
- [ ] **Safe `EXPLAIN ANALYZE`** (ADR-075), decided in `saveslot-core` from the guard verdict and the console's transaction state, executed by the session:
  - A read is explained as is.
  - A write is wrapped: `BEGIN … ROLLBACK` with no transaction open, a savepoint rolled back to inside one.
  - Refused, with the reason, where ADR-075 says (no `EXPLAIN ANALYZE` on the engine, transaction control, DDL, statements that cannot run in a transaction).
  - Read-only profiles refuse a write before `BEGIN`; production profiles confirm.
  - Cancel uses `cancel_until_idle`, and the rollback still runs. A lost connection is reported; nothing was committed.
  - History records the statement as explained, with the usual placeholders.
- [ ] **Plan tab:** opens as a result tab of the console.
  - A tree table: operation, relation and index, estimated and actual rows with the misestimate ratio, loops, self and total time, buffers; colour by self time; expand and collapse; the selected node's details (all fields, including `extra`).
  - Header: planning and execution time, and "Executed and rolled back" with what a rollback does not undo, when wrapped.
  - Advice listed with links to their nodes.
  - Raw text or JSON view; copy and export (an explicit save: plans can hold bound values).
- [ ] The last plan per statement is kept in memory in the console, for 15l's compare.

## Tests

- Unit: the wrap and refusal decisions for every guard class, transaction state and capability set.
- Integration on PostgreSQL and CockroachDB: `EXPLAIN ANALYZE` of `UPDATE`, `DELETE` and `INSERT` leaves a checksum of the table unchanged, outside and inside an open transaction; inside, the user's earlier uncommitted change is still there and still uncommitted. SQLite refuses `EXPLAIN ANALYZE` and explains with `EXPLAIN QUERY PLAN`.
- UI: the plan tab shows the tree and the rolled-back label; read-only profiles refuse; production profiles confirm; cancel leaves the session idle with no transaction left open by SaveSlot.

## Acceptance

Parent criterion 3: `EXPLAIN ANALYZE` of an `UPDATE` leaves the data unchanged on PostgreSQL and CockroachDB, outside and inside an open transaction, and the plan is marked as rolled back.

## Docs

`docs/user/query-performance.md`: explaining a statement, reading the plan tree, advice, and what "Executed and rolled back" means.

## Status

Done: Explain and Explain Analyze actions, the safe wrapping (integration-tested on PostgreSQL and CockroachDB, outside and inside a transaction), read-only refusal, production confirmation, the Plan panel with tree, advice and details, and the last plan per statement. Open: parameter prompts, history entry, plan export, expand/collapse, a UI test of the production confirmation and of cancel.
