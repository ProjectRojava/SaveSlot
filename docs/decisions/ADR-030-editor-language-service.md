# ADR-030: Language service in the query tab

Status: accepted (Phase 11k, first part)

## Decisions

1. **One analysis per edit burst, off the main thread.** Each edit bumps a counter and starts a 100 ms timer; when it fires the text is analysed on the background executor (`Analysis` is `Send + Sync`) and the result is applied only if no later edit happened. The model snapshot is rebuilt only when the model's `Arc` changes.
2. **Providers never wait for the analysis.** The editor kit's completion and hover providers are synchronous per request and typing is faster than the debounce, so a provider that finds the cached analysis older than the text analyses the current text itself (milliseconds for a script, ~11 ms p95 for completion on the 10k-table model, ADR-027). The cached analysis serves diagnostics.
3. **Parameters are masked, not parsed.** `:id` and `${var}` make a script unparsable for the plain dialect grammar, so analysis sees same-length filler (digits for bound values, underscores for text substitution). Offsets stay valid; diagnostics that touch a parameter are dropped.
4. **Diagnostics replace each other.** Every finished analysis resets the editor's diagnostic set, which also clears a server error underline; that underline is drawn again when the user clicks the error.
5. **Completion edits use the item's own range.** Items carry a text edit from the engine's `replace` range; the kit has no caret-inside-insert-text support, so snippets with a caret position put it at the end. The kit shows no icon per kind (spike S14), so the kind leads the `detail`.
6. **`lsp-types` is a direct dependency** of `saveslot-app`, pinned to the kit's version, because the kit's provider traits are written in it.
