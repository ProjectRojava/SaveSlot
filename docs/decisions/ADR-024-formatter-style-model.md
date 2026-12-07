# ADR-024: Formatter style model

- **Status:** Accepted. Phase 11a; implemented in 11i.

## Context
Teams disagree on SQL layout, so style must be configurable. The formatter must be safe to run on any file: idempotent, and
never dropping a comment or changing meaning.

## Decision
- **CST-based pretty printer** with a width-aware layout (groups, indent, soft breaks) in `saveslot-lang`. It formats tokens it
  understands and copies `OPAQUE_STMT`, dollar-quoted bodies and `ERROR` regions verbatim.
- **Settings in `code-style.toml`** (user scope now; workspace scope in Phase 17). Unknown keys are reported, not ignored.
  Defaults:

  | Key | Default | Values |
  |---|---|---|
  | `keyword_case` | `upper` | `upper`, `lower`, `preserve` |
  | `identifier_case` | `preserve` | `lower`, `upper`, `preserve` (unquoted only; quoted never change) |
  | `function_case` | `lower` | `upper`, `lower`, `preserve` |
  | `indent_size` | `4` | 1–16 spaces |
  | `comma_position` | `trailing` | `trailing`, `leading` |
  | `boolean_operator_position` | `leading` | `leading`, `trailing` (`AND`/`OR`) |
  | `max_line_width` | `100` | 40–400 |
  | `align_aliases` | `false` | bool |
  | `align_set_equals` | `false` | bool |
  | `blank_lines_between_statements` | `1` | 0–3 |

  Per-clause wrap rules (`select_list`, `where`, `join`, `values`) are `always | auto | never`, default `auto`.
- **Invariants, enforced by property tests:** `format(format(x)) == format(x)`; the token stream is unchanged except for
  whitespace and the case of keywords/unquoted identifiers; every comment survives, trailing comments stay trailing.
- **Scope:** format file or selection (snapped to whole statements). A file with syntax errors formats the parts that parse.

## Consequences
- Changing a default later changes users' output, so defaults are part of the user docs.
- Style matrix snapshots guard each key.
