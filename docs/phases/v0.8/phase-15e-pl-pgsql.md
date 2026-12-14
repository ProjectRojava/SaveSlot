# Phase 15e: PL/pgSQL bodies

| | |
|---|---|
| **Parent** | [Phase 15](phase-15-insight.md) §15.6 |
| **Depends on** | 15a (S21), 15b |
| **Unblocks** | 15g (rename variables), 15h (usages in routine bodies) |
| **Size** | L |

## Goal

Function, procedure and trigger bodies written in PL/pgSQL stop being opaque strings: they are highlighted, completed, checked and folded like the rest of the script, in consoles and in the routine editor (ED-17).

## Work

- [ ] **Grammar** (S21) in `saveslot-sql`: a PL/pgSQL entry point producing nodes in the same CST, with embedded SQL parsed by the SQL grammar. Error-tolerant like the SQL parser; constructs outside coverage become opaque statements.
- [ ] **Where it runs:** `CREATE FUNCTION/PROCEDURE … LANGUAGE plpgsql` bodies and `DO` blocks in consoles, and the routine editor's body (14j). Dollar-quoted and single-quoted bodies; offsets map back to the file.
- [ ] **Scope** in `saveslot-lang`: parameters (named and `$n`), declared variables, `%TYPE`/`%ROWTYPE`, `NEW`/`OLD`/`TG_*` in trigger functions, `FOUND`, record fields, loop variables, labels; embedded SQL resolves columns before variables per PostgreSQL's `plpgsql.variable_conflict` default (an ambiguous name is reported).
- [ ] **Features:**
  - Highlighting of PL/pgSQL keywords and variables.
  - Completion of variables, parameters and record fields, plus everything SQL completion gives inside embedded SQL.
  - Diagnostics: syntax errors and unresolved references at the right position; the inspections of 15b/15c on embedded SQL.
  - New inspection: unused variable or parameter (weak warning).
  - Folding of blocks, loops and `IF`/`CASE`.
- [ ] **CockroachDB:** constructs outside the subset the connected version accepts are reported by the version inspection (S21's table).

## Tests

- Parser snapshots over a PL/pgSQL corpus (the PostgreSQL regression `plpgsql` tests, fetched like the Phase 11 corpus), with an agreement threshold set from S21.
- Fuzz: no panic, offsets on UTF-8 boundaries, single-quoted bodies with `''`.
- Snapshot: diagnostics and completion `$0` fixtures inside bodies, including trigger functions.
- UI: the routine editor underlines an unresolved variable at the right place.

## Acceptance

Parent criterion 6: an unresolved variable in a PL/pgSQL body is flagged at the right position, in a console and in the routine editor, for dollar-quoted and single-quoted bodies.

## Docs

`docs/user/routines.md` and `docs/user/sql-editor.md`: PL/pgSQL support and its limits.

## Implementation note

The grammar lives in `saveslot-lang::plpgsql` (a tolerant statement-level reader over the unescaped body), not in `saveslot-sql`: it must hand embedded SQL to the analysis to resolve names, and `saveslot-sql` has no workspace dependencies. Embedded SQL syntax errors are never reported; `%TYPE`/`%ROWTYPE` are read but not resolved. PL/pgSQL variable rename (15g) is not done.
