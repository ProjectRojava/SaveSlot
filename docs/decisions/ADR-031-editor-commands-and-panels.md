# ADR-031: Editing commands, panels and what the editor kit cannot do

Status: accepted (Phase 11k, second part)

## Decisions

1. **Editing logic is pure and in `saveslot-lang`** (`editing.rs`): extend selection, fold ranges, comment toggling, duplicate/join/move, case conversion, the outline and "inner query at offset" are functions from text and offsets to ranges or `TextEdit`s, property-tested for panics and bounds. The query tab only applies the edit through `apply_lsp_edits` (one undo step) and sets the selection.
2. **Ctrl+W stays Close tab.** The roadmap named Ctrl+W / Ctrl+Shift+W for extend/shrink selection, but the editor's key context would shadow Close tab while typing. Extend and shrink are Alt+Up / Alt+Down, which the kit does not bind.
3. **Semantic highlighting layers on the kit's tree-sitter highlighter** (the kit offers a range-token provider, not a replacement). Token types use the theme's own names (`type`, `enum`, `property`, `variable`, `constructor`, `function`, `variable.special`, `keyword`) so every theme colours them; unresolved names get no token, the diagnostic underline already marks them. Modifiers are sent but the kit does not map them to styles.
4. **Go to declaration goes through the kit's definition provider.** An alias or with-query is a location in the same buffer. A model object has no location in a buffer, so the link carries the URI `saveslot://declaration/<offset>` and the kit's `show_document` hook asks the tab to open the object (`QueryEvent::OpenObject`, handled by the workspace like the search palette). The offset, not a stored target, identifies the name, so a stale hover cannot open the wrong object.
5. **Parameter info and `INSERT` column hints are one line under the editor**, not popups or inline hints: the kit has neither a signature-help popup nor inlay hints. The line is recomputed from the newest analysis when the caret moves and is empty while an edit is still being analysed. A toolbar button switches it off.
6. **Problems and Structure are tabs of the results area** next to Output, not separate tool windows; the app has no docking layer. Output, Problems and Structure share the area that shows no result.
7. **Fold candidates come from the parser.** After each analysis the tab gives the kit one candidate per start line (the widest wins), sorted, so statements, with-queries, subqueries, dollar-quoted bodies and block comments fold.
8. **Closing a console with a script asks first**, since closing discards its draft; quitting or crashing still keeps it.
