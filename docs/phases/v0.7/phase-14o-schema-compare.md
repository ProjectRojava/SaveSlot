# Phase 14o: Schema compare and migration

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.11 |
| **Depends on** | 14m, 14n |
| **Unblocks** | Phase 17 (snapshots of migrations) |
| **Size** | L |

## Goal

Compare two schemas, from live databases, snapshots or DDL files, and produce a reviewed migration script (SC-7, SC-8). The script is never run automatically.

## Work

- [ ] **Compare dialog.**
  - Each side is one of: a data source schema (or several), a saved snapshot, or a folder of DDL files (14n).
  - Live schemas are loaded to the level ADR-058 requires first, with progress and cancel.
  - Engines can be mixed only as ADR-058 allows.
- [ ] **Result view:**
  - A tree of objects grouped by status: only left, only right, different. Equal objects are hidden by default.
  - Each object's DDL side by side in `DiffView` text mode (14m).
  - Filters by kind and for destructive changes; rename suggestions shown, never applied.
- [ ] **Migration script.**
  - A checkbox per change. Checking a change also checks what it depends on.
  - Destructive changes start unchecked, marked and explained.
  - A direction toggle: left to right, or right to left.
  - The script opens in a console and is never run automatically.
  - It can be saved as a file. Its header comment names the source, the target (profile and schema names, never connection strings) and the time.
- [ ] **Snapshots.** **Save model snapshot** stores a schema's model in `saveslot.db` at a point in time; snapshots can be listed, deleted and compared later.

## Tests

- Unit: checking a change checks its dependencies; destructive changes start unchecked; the header holds no credentials.
- Integration on each engine: compare, apply the script, compare again.

## Acceptance

Comparing a database to a folder of DDL files generates a migration that, applied to the database, makes a second compare report zero differences.

## Docs

`docs/user/schema-tools.md`: comparing schemas and migrations.
