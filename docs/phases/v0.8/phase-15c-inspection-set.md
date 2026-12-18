# Phase 15c: Inspection set

| | |
|---|---|
| **Parent** | [Phase 15](phase-15-insight.md) §15.2 |
| **Depends on** | 15b |
| **Unblocks** | 15d |
| **Size** | L |

## Goal

The rest of ED-9, each inspection conservative enough to pass the gate set before it is on by default.

## Work

- [ ] Each inspection below gets metadata, at least five positive and five negative fixtures, annotations in the gate set where it fires, and its fixes named (implemented in 15d):
  - **Comparison type mismatch:** `text = int` without a cast, `uuid = text`, using the Phase 11 type rules. Unknown types never fire.
  - **`NOT IN (subquery)` with a nullable column:** nullability from the model, or a nullable expression; a column with `NOT NULL` or a `WHERE … IS NOT NULL` in the subquery does not fire.
  - **Unused CTE, unused alias.**
  - **`ORDER BY` without `LIMIT`/`OFFSET`/`FETCH` in a subquery or CTE.** A window's or an aggregate's `ORDER BY` never fires.
  - **Implicit cross join:** a comma join with no predicate linking the two sides.
  - **Column missing from `GROUP BY`:** functional dependency on a grouped primary key does not fire (PostgreSQL allows it).
  - **Non-sargable predicate:** a function or cast applied to a column that leads an index (the model's index keys), where an expression index on the same expression does not exist.
  - **`SELECT *` in a view definition or in `INSERT … SELECT`.**
  - **Unsupported or deprecated syntax for the server version:** a table of syntax and the versions that have it, per dialect (e.g. `MERGE … RETURNING` and `JSON_TABLE` before PostgreSQL 17, PostgreSQL-only syntax on CockroachDB); never fires when the version is unknown.
  - **Shadowing through `search_path`:** an unqualified name resolved in a schema that is not first in `search_path`, while an earlier schema has the same name in another kind, or the user can create one there.
- [ ] Inspections that need model data not loaded yet return nothing for that statement, as resolution does (`Unknown`).
- [ ] The regenerated `docs/user/inspections.md`.

## Tests

- Snapshot fixtures per inspection, per dialect where they differ (PostgreSQL, CockroachDB, SQLite).
- The gate set with every inspection on.
- Property: inspections never panic and never report a range outside the statement on fuzzed input (the Phase 11 fuzz inputs).

## Acceptance

Parent criterion 1 for every inspection in this subphase.

## Docs

`docs/user/inspections.md` regenerated.
