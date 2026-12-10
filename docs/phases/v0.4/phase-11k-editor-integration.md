# Phase 11k: Editor integration and editing commands

| | |
|---|---|
| **Parent** | [Phase 11](phase-11-language-engine.md) §11.4 (UI parts, ED-14, ED-15, ED-18) |
| **Depends on** | 11a (S14 outcome), 11g, 11h, 11i |
| **Unblocks** | 11l |
| **Size** | XL; split further if S14 forces the fallback editor |

## Goal

Wire the pure analysis outputs into the GPUI Kit `Editor` (or the fallback decided in 11a) and add the structural editing commands. All state in entities, analysis off the main thread, nothing computed in `render`.

## Work

- [x] Analysis service entity: owns the current `Analysis`, debounces at 100 ms, drops stale results, runs on a background task, observes model changes.
- [x] Semantic highlighting replaces tree-sitter for SQL buffers (ADR-023); JSON and Markdown unchanged.
- [x] Completion popup with icons, detail and a documentation side panel; accept/dismiss/trigger keys via actions and key contexts.
- [x] Parameter-info popup; hover popover and `Ctrl+Q` using the Phase 10 quick-doc component; inlay hints for `INSERT … VALUES` with a toggle.
- [ ] Diagnostics: gutter marks, underlines with severity, tooltip message, and a new **Problems** tool window listing them per file with click-to-navigate. *Open: no gutter marks (the kit draws underlines only); Problems is a tab, not a separate tool window.*
- [x] Go to declaration: `Ctrl+Click` / `Ctrl+B`; tables open the explorer node or source tab, aliases and CTEs jump in file.
- [ ] Editing: multi-cursor and column selection (per S14), folding (statements, CTEs, parenthesised subqueries, dollar-quoted bodies), extend/shrink selection by CST node (`Ctrl+W` / `Ctrl+Shift+W`), toggle line/block comment, duplicate line, move statement up/down, case conversion, join lines, format selection/file. *Open: multi-cursor and column selection were never checked against S14.*
- [x] **Structure** tool window: statements → CTEs → subqueries, click to navigate, follows the caret.
- [ ] All new actions in `actions.rs` / `keymap.rs`, appear in the shortcut settings; strings via Fluent. *Open: the new labels are English literals, not Fluent strings yet.*
- [x] `docs/user/editor.md` sections for the above.

## Tests

- UI tests prove wiring only (completion accept inserts text, diagnostics appear, extend selection walks the tree, folding ranges). Logic stays tested in 11g–11i.
- Run UI suites more than once to catch flakiness.

## Acceptance

Criteria 1, 2 and 8 hold end to end in the app. Report honestly what was not seen in a real window.

## Implementation notes (first part)

Done, wired in `query_tab/language.rs` (ADR-030): the analysis service (100 ms debounce, background thread, stale results dropped, rebuilt when the model changes), diagnostics underlines with severity and message, the completion provider (menu opens as you type or with Ctrl/Cmd+Space), hover, and **Format** (Alt+L; selection or whole file, one undo step, `code-style.toml`).

Not done yet (work items above stay open): semantic highlighting, parameter-info popup, inlay hints (kit gap), `Ctrl+Q` quick doc, gutter marks and the Problems tool window, go to declaration, multi-cursor/column selection checks, folding, extend/shrink selection, comment toggle, duplicate/move/join lines, case conversion, the Structure window, Fluent strings, and the S14 real-window checks (semantic-token modifiers, the 5k-line buffer, `Ctrl+W` against the app keymap).

Not verified: nothing was seen in a real window; tests drive the tab on the fake session and call the providers directly.

## Implementation notes (second part, ADR-031)

Done: semantic highlighting (kit range-token provider on top of tree-sitter, theme vocabulary); parameter info and `INSERT … VALUES` column hints as one line under the editor with a toggle (the kit has no signature popup or inlay hints); Ctrl+Q shows the hover card; go to declaration (Ctrl/Cmd+B, Ctrl/Cmd+click; aliases and CTEs in the buffer, tables and views open through the workspace like the search palette); **Problems** and **Structure** as tabs next to Output (click to jump, Structure follows the caret); fold candidates from the parser (statements, CTEs, subqueries, dollar-quoted bodies, block comments) plus Fold all / Unfold all; extend/shrink selection (Alt+Up/Down), toggle line and block comment, duplicate line, move statement up/down, join lines, case conversion, all as pure functions in `saveslot-lang/src/editing.rs`; shortcuts in `keymap.rs` (so they appear in the shortcut settings); `docs/user/sql-editor.md`.

Not done: gutter marks for severity (the kit draws underlines only), multi-cursor / column selection checks against S14, Fluent strings for the new labels (they are English literals like the rest of the query tab), the real-window S14 checks (semantic-token modifiers are not styled by the kit, the 5k-line buffer, key chords against the app keymap). Problems and Structure are tabs, not separate tool windows. Ctrl+W stays Close tab (extend selection is Alt+Up).

Not verified: nothing was seen in a real window; tests call the commands directly (no key was pressed) and the providers through test accessors.

