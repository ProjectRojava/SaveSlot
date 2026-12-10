# ADR-023: Highlighting source for SQL

- **Status:** Accepted. Phase 11a; implemented in 11h (tokens) and 11k (wiring).

## Context
tree-sitter highlighting knows syntax only. It cannot tell a table from a column, a CTE from a view, or an unresolved name,
and it misreads CockroachDB syntax and dollar bodies. S14 found the editor accepts semantic tokens through
`DocumentRangeSemanticTokensProvider`, resolved against the theme by type name.

## Decision
- **SQL buffers are coloured from `saveslot-lang` semantic tokens.** The token legend (table, view, column, alias, CTE, function,
  parameter, keyword, unresolved, local) maps each type to a name in the active theme's vocabulary, so theme switches recolour
  with no extra work (ADR-014).
- **Syntax-only fallback:** until an analysis exists (first paint, huge file), keywords, strings, numbers and comments come from
  the parser's token kinds, not tree-sitter, so there is no flash of a second palette.
- **tree-sitter stays for JSON and Markdown** and for non-SQL editors.
- **Unresolved names** are dimmed through the token type and underlined by a diagnostic; the model's load level decides between
  "unknown, not loaded yet" (no mark) and "unresolved" (mark).
- Token modifiers are not styled by the editor today (S14); we do not depend on them.

## Consequences
- Highlighting quality follows the analysis, so it is tested as data (token snapshots), not visually.
- The editor's SQL tree-sitter feature can be dropped from SQL buffers once 11k lands.
