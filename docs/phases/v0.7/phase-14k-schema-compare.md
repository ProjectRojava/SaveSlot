# Phase 14k: Schema compare and migration

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.8 |
| **Depends on** | 14b, 14c, 14d, 14j |
| **Unblocks** | Nothing |
| **Size** | L |

## Goal

Compare two schemas, from live databases, snapshots or DDL files, and produce a reviewed migration script (SC-7, SC-8). The script is never run automatically.

## Work

- [ ] Compare dialog: left and right each any of: data source schema(s), a saved model snapshot, a folder of `.sql` DDL files (parsed into a temporary model via `saveslot-sql` + a DDL-to-model builder for the supported statements).
- [ ] Result view: tree of objects grouped by status (only left, only right, different, equal hidden by default), per-object side-by-side DDL diff in `DiffView` (text mode), filters by kind and by destructive.
- [ ] Migration script: checkboxes per change (dependencies auto-checked), destructive changes unchecked by default and marked, direction toggle (left → right or right → left), generated script opens in a console (never auto-run), save as file with a header comment listing source, target, and timestamp.
- [ ] Snapshots: "Save model snapshot" of a schema at a point in time (to `saveslot.db`), comparable later.

## Tests

- Unit: DDL-to-model builder, including unsupported statements being reported rather than ignored.
- Unit: checking a change also checks its dependencies; destructive changes start unchecked.
- Integration: compare, apply, compare again on each engine.

## Acceptance

Comparing a database to a folder of DDL files generates a migration that, applied to the database, makes a second compare report zero differences.
