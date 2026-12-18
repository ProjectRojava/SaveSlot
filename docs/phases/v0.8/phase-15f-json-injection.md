# Phase 15f: JSON and JSONPath in string literals

| | |
|---|---|
| **Parent** | [Phase 15](phase-15-insight.md) §15.6 |
| **Depends on** | 15b |
| **Unblocks** | — |
| **Size** | M |

## Goal

A string literal that is JSON or JSONPath is highlighted and checked as such, so a missing quote or bracket shows before the server complains (ED-19).

## Work

- [ ] **Detection** from the analysis, never from the text alone:
  - JSON: a literal cast to `json`/`jsonb`, assigned to or compared with a `json`/`jsonb` column, or passed to a JSON function or operator in the model's function catalog.
  - JSONPath: a literal cast to `jsonpath`, the right side of `@?`/`@@`, or the path argument of the `jsonb_path_*` functions; only on dialects with JSONPath (a `Dialect` flag).
- [ ] **JSON:** highlighting (keys, strings, numbers, literals) and validation with the error at the right offset. Offsets map through the SQL literal's escaping (`''`, `E'…'` escapes).
- [ ] **JSONPath:** a small parser for PostgreSQL's syntax (`lax`/`strict`, `$`, accessors, `[*]`, filters `?( … )`, `like_regex`, methods, variables) in `saveslot-lang`; highlighting and validation.
- [ ] Findings use the inspection framework (`json-syntax`, `jsonpath-syntax`), so they can be turned off and suppressed.

## Tests

- Snapshot: positive and negative fixtures for detection and for each validator.
- Property: offsets inside literals with escapes and multi-byte characters stay on UTF-8 boundaries and point at the right character.

## Acceptance

A malformed JSON literal in `'{"a": }'::jsonb` and a malformed path in `jsonb_path_query(doc, '$.a[')` are underlined at the error, and valid ones are not.

## Docs

`docs/user/sql-editor.md`: JSON and JSONPath in strings.
