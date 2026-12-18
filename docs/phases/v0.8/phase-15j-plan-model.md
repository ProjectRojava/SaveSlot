# Phase 15j: Plan model, parsers and advice

| | |
|---|---|
| **Parent** | [Phase 15](phase-15-insight.md) §15.8 |
| **Depends on** | 15a (ADR-075, S22) |
| **Unblocks** | 15k, 15l |
| **Size** | L |

## Goal

One plan model for every engine, filled by tolerant parsers and analysed by pure code, so the plan views, advice and compare never branch on the engine.

## Work

- [ ] **Model** (ADR-075, in the place it chose): `Plan`, `PlanNode`, totals (planning and execution time, rows), whether it was analysed, and `extra` for everything else per node. Derived values: self time (total minus children, per loop), misestimate ratio, share of total.
- [ ] **Parsers:**
  - PostgreSQL `FORMAT JSON`, plain and `ANALYZE, BUFFERS`; parallel workers, subplans, `InitPlan`s, CTE scans, partitions.
  - CockroachDB `EXPLAIN (VERBOSE)` and `EXPLAIN ANALYZE (VERBOSE)` in the form S22 chose; the DistSQL diagram data where S22 showed it can be decoded locally.
  - SQLite `EXPLAIN QUERY PLAN` rows (id, parent, detail) into a tree with operations recognised from the detail text.
  - Unknown fields and node types are kept (`extra`, a generic node), never rejected; a parse failure falls back to the raw text, which the plan tab still shows.
- [ ] **Advice** (VZ-5), each a rule with an id, a message and the node it points at:
  - Sequential scan of a large table (the model's row estimate) under a selective filter.
  - Estimated against actual rows off by more than 10×.
  - Sort or hash spilling to disk.
  - Nested loop over a large outer input.
  - Many rows removed by a filter compared with rows returned.
- [ ] **Node matching** for compare (15l): match two plans' nodes by structure and relation, report matched, added and removed nodes with deltas.
- [ ] **Explain statements:** `Dialect::explain_sql` extended to the forms S22 chose (JSON, verbose, DistSQL, generic plan), returning `None` where the engine has no such form.

## Tests

- Snapshot: every S22 fixture parses to a stable model (rounded numbers); raw text is kept for each.
- Property: parsers never panic on mutated fixtures; self times are never negative; matching a plan with itself matches every node.
- Unit: each advice rule on crafted plans, firing and not firing; node matching on plans before and after adding an index.
- Perf: parsing the 500-node fixture stays well inside the 300 ms render budget of parent criterion 4.

## Acceptance

Every plan in the S22 corpus parses, from every supported PostgreSQL version, both CockroachDB majors and SQLite; advice and matching pass their crafted cases.

## Docs

None (no user-visible change yet).

## Status

Done in `saveslot-core::plan`: model, the three parsers, advice, matching, tree layout and flame geometry. Open: parsers are tested on the PostgreSQL 18 and CockroachDB 26 corpus only (other versions need captures); `Dialect::explain_sql` is unchanged, the forms live in `plan::explain_request`; the DistSQL decode.
