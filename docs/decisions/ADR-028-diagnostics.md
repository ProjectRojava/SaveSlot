# ADR-028: Diagnostics and semantic tokens

Status: accepted (Phase 11h)

## Decisions

1. **Only proven facts are reported.** A diagnostic comes from `Resolved::NotFound` or `Ambiguous`, never from `Unknown` (unloaded columns, schemas not read, tables the script creates, functions, unknown types). A false squiggle costs more trust than a missed one.
2. **A statement with a syntax error gets no name diagnostics.** Text that does not parse is being typed; the names after the error may simply not exist yet. The syntax error itself is reported (one per mistake, ADR-022).
3. **A column is not reported where the query has no sources at all** (`SELECT u.email` before `FROM` is typed). The engine would reject it, but it is the commonest state while typing.
4. **Aliases typed later still flash.** `SELECT u.email FROM users` reports `u.email` until `u` is written; the editor's 100 ms debounce keeps this short. Tables and ambiguity are never reported mid-edit in the prefix test.
5. **The token legend is part of the API.** `SemanticKind` discriminants and `TOKEN_LEGEND` / `MODIFIER_LEGEND` are stable; hosts register them once. Tokens are sorted and disjoint; where two overlap the first wins. Names the analysis cannot decide get no token, so the host's syntax colours show.
6. **Declarations are ranges or model ids.** Aliases and `WITH` names lead to their range in the file (`Source::decl`, `CteDef::decl`), relations and routines to an `ObjectId`, model columns to `(ObjectId, name)`. Select-list aliases and script-local tables have no target yet.
7. **Staleness is the caller's:** `FileContext::version` is echoed by `Analysis::version()`, and the caller drops results older than the text.
