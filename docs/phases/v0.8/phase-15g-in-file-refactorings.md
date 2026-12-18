# Phase 15g: In-file refactorings

| | |
|---|---|
| **Parent** | [Phase 15](phase-15-insight.md) §15.4 |
| **Depends on** | 15a (ADR-074, S30), 15e |
| **Unblocks** | 15h |
| **Size** | L |

## Goal

Restructure a statement without retyping it, and without changing what it means (ED-11, in-file part).

## Work

- [ ] **Rename** an alias, a CTE, a CTE column or a PL/pgSQL variable or parameter: every reference in scope changes together. Inline with linked editing if S30 allows, a small dialog otherwise. A name that would collide in scope is refused with the reason.
- [ ] **Introduce alias** for a relation, rewriting its qualified column references.
- [ ] **Extract subquery to CTE:** the subquery at the caret becomes a named CTE; a correlated subquery is refused with the reason.
- [ ] **Inline CTE:** a CTE used once (or every use, on request) replaced by its subquery; refused for recursive CTEs and, on PostgreSQL, for `MATERIALIZED` ones.
- [ ] **Expand `*`** to the column list from the model (or from the subquery's shape); **collapse** a column list to `*` when it equals the source's columns in order.
- [ ] All refactorings are pure functions in `saveslot-lang` returning `TextEdit`s, formatted with the user's code style where they add text; each is one undo step and offered in the `Alt+Enter` menu and the editor's context menu.

## Tests

- Snapshot: before/after for each refactoring, per dialect where it differs, including the refusals.
- Property: on generated statements, a refactoring keeps the meaning: the analysis and the result shape (`query_shape`) before and after are the same, and the output parses without errors.
- UI: inline rename (or the dialog) changes every reference and is one undo step.

## Acceptance

Each refactoring above works on the fixtures, refuses where listed, and passes the meaning property test.

## Docs

`docs/user/sql-editor.md`: refactorings.
