# Phase 15h: Find usages and database object rename

| | |
|---|---|
| **Parent** | [Phase 15](phase-15-insight.md) §15.4 |
| **Depends on** | 15e, 15g; 15a (ADR-074); Phase 14 (generators, runner) |
| **Unblocks** | Phase 17 (usages through the file index) |
| **Size** | L |

## Goal

See everywhere a table or column is used, and rename it in the database and in every script that names it, with a preview of every change and nothing applied by surprise (NAV-3, ED-11).

## Work

- [ ] **Reference search** (ADR-074 scope): open consoles, saved console drafts, the model's view and routine sources (PL/pgSQL bodies through 15e), dependencies from the model, and an optional folder of `.sql` files chosen by the user. Files are read and analysed on a background thread, per statement, with a progress line and Cancel. A reference is a resolved name, never a text match; unresolved candidates with the same spelling are listed apart as "possible".
- [ ] **Find usages** (`Alt+F7` on an object or column, in the editor or the explorer): a Find panel grouped by source and by read or write, with navigation. Model sources open their object (view source, routine editor).
- [ ] **Database object rename** (table, view, column, sequence, function, schema):
  - The new name is checked against the model (collisions, quoting).
  - DDL from the Phase 14 generator: `ALTER … RENAME`, plus what ADR-074 lists per engine (PL/pgSQL and string bodies rewritten with `CREATE OR REPLACE`; on CockroachDB, dependent views dropped and recreated in diff-engine order).
  - The preview tree: every occurrence (file, line, before/after) and every statement, each with a checkbox.
  - Applying: file and console edits all or none (ADR-074); the DDL through the runner with the usual read-only refusal and production confirmation, or **Open in console**. File edits and DDL are confirmed separately, and the preview says which has run.
  - The model refreshes after the DDL; open tabs on the renamed object follow it.

## Tests

- Unit: reference search over a generated folder; the edit set for a rename; all or none when a write fails (a read-only file mid-way); refusal when a file changed since the search.
- Integration on PostgreSQL, CockroachDB and SQLite: renaming a table with two dependent views and (PostgreSQL, CockroachDB) a PL/pgSQL function; the views and function work afterwards.
- UI: the preview lists every occurrence; unticked ones stay untouched; read-only profiles refuse the DDL and production ones confirm.

## Acceptance

Parent criterion 2: renaming a table rewrites its references in a 500-file folder, the open consoles, two views and one PL/pgSQL function, with a correct preview, on PostgreSQL and CockroachDB (SQLite: folder, consoles and views). Unticking an occurrence leaves it untouched; a failing file write leaves every file as it was.

## Docs

`docs/user/search-and-navigation.md`: find usages. `docs/user/schema-tools.md`: renaming objects and what changes where.

## Status

Done: resolved-usage search and rename edits (`saveslot-lang::usages`), `ALTER … RENAME` statements with collision checks, search and rename plans over many sources with cancel, all-or-none file rewrite and folder reading (`saveslot-store::script_files`), and *Find usages* for the current script. Open: searching other consoles, drafts, model sources and a folder from the UI with progress; the Find panel; the rename dialog with its preview tree and checkboxes; DDL through the runner with the guard and production confirmation; PL/pgSQL and string-body rewrites; CockroachDB view drop and recreate; model refresh and tabs following; integration and UI tests; the 500-file acceptance check.
