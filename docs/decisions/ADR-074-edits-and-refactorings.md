# ADR-074: Edits and refactorings

- **Status:** Accepted (Phase 15a); implemented by 15g and 15h.

## Decision

1. **An edit set** is a list of text edits per document (an open console, a saved draft, a file on disk) plus an optional list of schema statements of the ADR-059 type. It is assembled in `saveslot-app`, which already sees both `saveslot-lang` (text edits) and `saveslot-schema` (statements); neither crate needs to know the other's type.
2. **Preview first.** The edit set is shown as a tree with a checkbox per occurrence and per statement. An unticked item is not applied. Nothing is applied from the preview of a rename except what the user ticked.
3. **File edits are applied all or none.** Every file is written to a temporary file in its own folder, then all are renamed into place; if any step fails, the files already replaced are put back from their originals and the user is told which file failed. A file whose modification time or length changed since the search is refused, not overwritten. Consoles and drafts are edited in memory, one undo step per console.
4. **DDL never runs from a refactoring.** It goes through the schema runner (ADR-059) with its read-only refusal and production confirmation, or opens in a console. File edits and DDL are confirmed separately, and the preview says which of them has run.
5. **Rename per engine** is checked by integration tests, not assumed:
   - PostgreSQL: views, rules and `BEGIN ATOMIC` bodies are bound by OID and follow a rename. PL/pgSQL and other string bodies do not; they are rewritten with `CREATE OR REPLACE`.
   - CockroachDB: renaming a table or column that a view depends on is refused, so the dependent views are dropped and recreated around the rename, in the order the diff engine uses (ADR-058).
   - SQLite: `ALTER TABLE … RENAME` rewrites views and triggers itself.
6. **Search scope until Phase 17:** open consoles, saved drafts, the model's view and routine sources, and a folder the user chooses, read and analysed on a background thread per statement, with progress and Cancel. A reference is a resolved name, never a text match; same-spelling candidates that do not resolve are listed apart as "possible" and are not ticked.
7. **In-file refactorings** are pure functions in `saveslot-lang` returning `TextEdit`s, formatted with the user's code style where they add text, and tested by a meaning property: the analysis and the result shape before and after are the same.

## Consequences

A rename can leave PL/pgSQL bodies that build SQL in strings untouched; the preview lists only what the analysis can see. Until Phase 17 a rename cannot reach files outside the chosen folder.
