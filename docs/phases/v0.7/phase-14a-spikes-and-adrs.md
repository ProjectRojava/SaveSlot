# Phase 14a: Spikes and decisions

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.1 |
| **Depends on** | Phases 10, 11, 13 |
| **Unblocks** | 14b (ADR-059, S26), 14c (ADR-058, ADR-059), 14d (ADR-058), 14q (S20), 14r (S19) |
| **Size** | M |

## Goal

Settle what counts as a schema change, where the schema code lives, how DDL behaves on CockroachDB, and whether the diagram canvas and layout can meet their targets. No product code ships here.

## Work

- [ ] **ADR-058: diff semantics.**
  - Identity across the two sides: by kind, schema and name, never by OID; routines also by argument types, so overloads stay apart.
  - Constraints and indexes match by name within their table. Where names are generated or missing (SQLite), they match by definition.
  - Renames are only ever suggested (same columns, different name), never applied automatically.
  - Normalisation: types to one spelling per dialect (the `type_map` normaliser); defaults, check expressions and index predicates through the parser into a canonical form, not compared as text. These rules are what stop false differences between a server and a DDL file.
  - Which fields each kind compares and which it ignores (OIDs, introspection times, statistics); column order ignored unless asked.
  - Which model level each comparison needs: Structure for tables, Sources for view and routine bodies and grants.
  - Whether a compare may span engines (PostgreSQL ↔ CockroachDB, SQLite ↔ PostgreSQL), and if so how the target dialect is chosen.
- [ ] **ADR-059: schema crate and statements.**
  - Where the diff engine, the DDL generators and the DDL-to-model builder live. They cannot sit in `saveslot-model` and also use the formatter, because `saveslot-lang` (which has the formatter) depends on `saveslot-model`. The proposal is a new pure crate `saveslot-schema` → `saveslot-model`, `saveslot-lang`, `saveslot-sql`, `saveslot-core`.
  - The generator returns statements, not one string. Each statement carries its SQL, the object it touches, where it runs, and whether it is destructive and why. Where it runs is one of: inside the change's transaction, before `BEGIN`, after `COMMIT` (SQLite's `PRAGMA foreign_keys`), or on its own with no transaction (`CREATE INDEX CONCURRENTLY`).
  - What happens to today's DDL code: `saveslot-core::describe::format_pg_ddl` (the DDL tab) and `table_copy::copy_ddl` (copy structure) are replaced by the generator or built on it.
  - The new `Capabilities` flags the UI needs (ADR-017), for example transactional DDL, `DROP … CASCADE`, routines, triggers and concurrent index builds.
  - How the runner (14b) treats a failure reported after `COMMIT` (from S26).
- [ ] **Spike S26: DDL on CockroachDB.** S21–S25 are reserved by Phases 15–17, so this is S26.
  - Which `ALTER`s work, and which need a session setting or do not exist (column type changes in particular).
  - DDL in an explicit transaction: what is refused, what is deferred to a schema-change job after `COMMIT`, how a failure after `COMMIT` is reported (check whether it is `XXA00`), and whether anything is left half applied.
  - How long schema changes take: this sets how many random pairs the nightly property test (14e) can afford. If 1,000 pairs a night are not affordable on CockroachDB, S26 amends parent criterion 1 with the count it justifies, as S17 amended §13.4.
  - How errors in routine bodies report their position (14j).
  - How CockroachDB's partitioning and hash-sharded indexes map onto the model (14c, 14h).
  - Also confirm on the supported PostgreSQL versions which statements cannot run in a transaction (`CREATE INDEX CONCURRENTLY`, `ALTER TYPE … ADD VALUE` and the use of a new enum value before `COMMIT`).
- [ ] **Spike S19: diagram canvas.** A GPUI custom element drawing 200 table boxes with columns and 400 orthogonal edges: pan and zoom at 60 fps, hit testing, culling, text at small zoom levels (names only below a threshold).
- [ ] **Spike S20: layout and image export.**
  - Layered (Sugiyama) layout: existing crates (e.g. `layout-rs`, `rust-sugiyama`) against a SaveSlot implementation (cycle removal → layering → crossing reduction → coordinates → orthogonal edge routing). Target < 2 s for 200 tables, off the UI thread.
  - SVG and PNG output without GPUI: which rasteriser, and what it adds to the binary.
- [ ] Record the crate decision in CLAUDE.md (crate list, dependency rules, next free ADR) and `scripts/check-deps.sh`; allow `saveslot-conformance` to use the new crate for the live property test.

## Tests

- None beyond the spike harnesses (in `spikes/`, outside the workspace).

## Acceptance

1. `docs/decisions/spikes.md` has S19, S20 and S26 with numbers, the machine, and go / limit / fallback.
2. ADR-058 and ADR-059 are written; CLAUDE.md and `check-deps.sh` match ADR-059.

## Definition of done

14b, 14c and 14d can start without open questions about identity, normalisation, crate placement, statement flags or CockroachDB's transaction behaviour.

## Implementation notes

- ADR-058, ADR-059 and S19, S20, S26 (`docs/decisions/spikes.md`) are written.
- S19 did not show 60 fps: the machine rendered in software. 14r has to re-measure on a GPU.
- `saveslot-conformance` does not depend on `saveslot-schema` yet; 14e's live property test adds it.
