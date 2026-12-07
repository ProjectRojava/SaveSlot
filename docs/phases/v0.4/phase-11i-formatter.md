# Phase 11i: Formatter

| | |
|---|---|
| **Parent** | [Phase 11](phase-11-language-engine.md) §11.4 (ED-6) |
| **Depends on** | 11c, 11d; ADR-024 from 11a |
| **Unblocks** | 11k (format command), 11m (formatter fuzz) |
| **Size** | L |

## Goal

A CST-based formatter that is idempotent and never loses a comment or changes meaning. It lives in `saveslot-lang` (or `saveslot-sql` if the ADR decides so) and is independent of the editor.

## Work

- [ ] Pretty-printer over the CST with a width-aware layout engine (group, indent, soft break).
- [ ] Style keys in `code-style.toml`: keyword case, identifier case (unquoted only), function name case, indent size, comma position, `AND`/`OR` placement, max line width, align aliases, align `=` in `SET`, per-clause wrap rules, blank lines between statements.
- [ ] Comment preservation: line and block comments attach to the nearest node and survive in place (trailing comments stay trailing).
- [ ] `OPAQUE_STMT` and dollar-quoted bodies are emitted verbatim; `ERROR` regions are left untouched. A file with syntax errors formats what it can.
- [ ] Format selection (snaps to whole statements) and format file.
- [ ] Settings loader for `code-style.toml` with typed errors and defaults; user doc section.

## Tests

- Style-matrix snapshots (each key toggled over a shared fixture set).
- Property: `format(format(x)) == format(x)`.
- Property: token stream preserved modulo whitespace and keyword/identifier case; every comment present.
- Corpus idempotence run arrives with 11m.

## Acceptance

Criterion 4 on the fixtures available at this point (full corpus confirmed in 11m); documented defaults.
