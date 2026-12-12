# Phase 14n: DDL files to model

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.10 |
| **Depends on** | 14h, 14i, Phase 11 (parser) |
| **Unblocks** | 14o; Phase 17 (DDL data source, SC-11) |
| **Size** | L |

## Goal

Read a folder of `.sql` files into a model, so schema compare can use DDL files as one side, and Phase 17 can open such a folder as a data source.

## Work

- [ ] **Builder.** `CREATE`, `ALTER`, `COMMENT` and `GRANT` statements are applied in order to a model, per dialect (PostgreSQL, CockroachDB, SQLite).
- [ ] **Several files** are read in name order. References to objects defined later are resolved at the end.
- [ ] **Normalisation** is the same as the diff engine's (ADR-058). A file that says `int` and a server that says `integer` then compare equal.
- [ ] **Reporting.** Unsupported statements and parse errors are reported with file, line and statement, never ignored silently. Data statements in the files are skipped, with a note.
- [ ] Fill the gaps in `saveslot-sql`'s DDL grammar that the round trip below finds.

## Tests

- Property, offline (no servers): for random schemas per dialect, parsing the generator's script gives back the same model.
- Unit: each statement kind; reports for unsupported statements and parse errors.

## Acceptance

1. For every fixture schema, the generator's script parses back into the same model on each dialect.
2. A file with an unsupported statement reports it with its file and line.
