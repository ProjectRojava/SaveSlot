# Phase 11j: Query parameters

| | |
|---|---|
| **Parent** | [Phase 11](phase-11-language-engine.md) §11.4 (ED-7) |
| **Depends on** | 11b (parameter tokens), 11e (type inference); independent of the other IDE chunks |
| **Unblocks** | none |
| **Size** | M |

## Goal

`:id`, `?`, `$1` and `${var}` in a script prompt for values, which are bound as parameters. Never interpolated, except for `${var}` text substitution, which shows the final SQL first.

## Work

- [ ] Parameter extraction from the CST using the dialect's configured patterns; ignores matches inside strings, comments and dollar bodies.
- [ ] Configurable patterns per dialect in settings; ambiguity rule between `?` (operator in PG JSON ops) and positional markers documented and tested.
- [ ] Rewrite to the driver's placeholder form (`$n::text::<type>`, ADR-003) with a typed bind list; same name used twice binds one value.
- [ ] Type inference from context (`id = :id` → column type); falls back to text.
- [ ] Parameter dialog: name, inferred type, value, `NULL` toggle, history of previous values per file (stored locally via `saveslot-store`, never for secrets-marked names).
- [ ] `${var}` text substitution mode: dialog previews the final SQL; substituted text is never treated as bound data. Guard rails (11f) classify the *final* statement.
- [ ] History records placeholders, not values (CLAUDE.md secrets rule).

## Tests

- Extraction table tests (strings, comments, casts `::`, JSON `?`, repeated names).
- Integration on PG, CRDB, SQLite: value is bound, verified through the statement text the server sees (`pg_stat_statements` or server log where available, otherwise by an injection-shaped value like `1; DROP …` that stays inert).
- UI: dialog remembers the last value.

## Acceptance

Criterion 7: `SELECT * FROM t WHERE id = :id` prompts, remembers the last value and binds it as a parameter.
