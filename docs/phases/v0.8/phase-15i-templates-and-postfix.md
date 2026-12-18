# Phase 15i: Live templates, postfix completion and settings scopes

| | |
|---|---|
| **Parent** | [Phase 15](phase-15-insight.md) §15.5 |
| **Depends on** | 15b (scope loader); 15a (S30: snippet placeholders) |
| **Unblocks** | Phase 17 (workspace scope) |
| **Size** | M |

## Goal

Common statements are a few keystrokes away, and every user-editable language setting is read the same way, ready for Phase 17's workspace scope (ED-12, ED-13, CU-7).

## Work

- [ ] **Live templates:**
  - Template files in the config folder's `templates/` (TOML): abbreviation, description, body with `$VAR$` placeholders and `$END$`, contexts (statement start, expression, DDL), per-variable expressions (`tableName()`, `columnsOf(table)`, `date()`, a default).
  - Expansion through completion (the abbreviation appears as an item in its context) and with `Tab`; placeholders as tab stops if S30 allows, plain insertion with the first placeholder selected otherwise.
  - Shipped set: `sel`, `selw`, `ins`, `upd`, `del`, `cte`, `exists`, `case`, `tx`; user templates override shipped ones by abbreviation.
  - A template editor in settings: list, edit with a live preview, reset a shipped one.
- [ ] **Postfix completion:** `table.sel`, `table.count`, `expr.isnull`, `expr.cast`, `query.exists`, offered only where the receiver resolves (a relation, an expression, a query).
- [ ] **Scopes (CU-7):** code style (`code-style.toml`), inspection profiles, live templates and extractors (`extractors/`) are all read through the ADR-073 loader. Behaviour does not change while there is only the user scope; a test with two scopes proves the merge.
- [ ] Expansion logic is pure (`saveslot-lang`); the app only applies edits and placeholders.

## Tests

- Snapshot: each shipped template and postfix template in its context, and not outside it.
- Unit: template file parsing and errors (reported, the rest still load); variable expressions; scope merging with two scopes for every kind.
- UI: `sel` + `Tab` expands and places the caret; a user template overrides a shipped one.

## Acceptance

The shipped templates and postfix completions expand in their contexts; code style, inspection profiles, templates and extractors are all read through the one loader.

## Docs

`docs/user/sql-editor.md`: live templates and postfix completion. `docs/user/settings.md`: which files hold code style, inspection profiles, templates and extractors.

## Status

Done: template files and parsing with per-template errors, the shipped set, expansion with `date()`, `tableName()` and `columnsOf()`, completion in context, postfix completion, and the loader for code style, inspection profiles, templates and extractors with two-scope tests. Open: the template editor in settings, `Tab` expansion, tab-stop chains.
