# Phase 11l: Execution UX: consoles, result tabs, Output

| | |
|---|---|
| **Parent** | [Phase 11](phase-11-language-engine.md) §11.5 (ED-16, RUN-1–RUN-3) |
| **Depends on** | 11b (statement ranges), 11e (nested statements); 11f and 11j plug into the run pipeline; UI parts follow 11k |
| **Unblocks** | none |
| **Size** | L |

## Goal

Running SQL feels like an IDE console: the right statement runs, results are organised in tabs, and everything that happened is visible in an Output timeline.

## Work

- [x] **Run at caret** from parser ranges: the statement containing the caret (no `;` needed); between statements → the previous one; optional chooser popup for nested subqueries.
- [ ] Per-console data source, database and schema selectors in the toolbar; changing schema issues `SET search_path` and updates the analysis context (11e `FileContext`). *Open: no data-source selector; one workspace is one profile.*
- [x] Consoles: unlimited per data source, auto-named `console 1…`, persisted via Phase 9 drafts, listed in Services.
- [x] Result tabs: one per row-returning statement; pin keeps a tab (next run opens a new one); close others; rename.
- [x] **Output** tool window: timeline of executed statements (time, duration, rows, outcome), notices and warnings, errors with click-to-source (jumps to statement and error position via `error_offset_in_document`).
- [x] Run pipeline order: parse → classify (11f) → parameters (11j) → execute. Cancellation uses `cancel_until_idle`.
- [x] Guard destructive paths: closing a pinned tab or a console with unsaved draft.

## Tests

- Unit: run-at-caret selection table (inside, between, at EOF, in a nested subquery, with comments).
- UI: pinning behaviour, Output entries and click-to-source, console naming and persistence.
- Integration: schema selector changes `search_path` on the session (PG/CRDB) or is hidden where capabilities say so.

## Acceptance

Run at caret picks the right statement in all table cases; pinned tabs survive subsequent runs; Output shows every executed statement with outcome.

## Implementation notes

Done: run at caret by parser ranges (`saveslot-sql::statement_at`: between statements the previous one, a comment or indentation directly above a statement belongs to it), result-tab pin / rename / close / close others (a pinned tab asks before closing; Close others keeps pinned tabs), the Output timeline (kept across runs, time in UTC, click-to-source through `go_to_error`), the schema selector (`query_tab/schema.rs`, hidden without `Capabilities::SCHEMAS`, tells the analysis its `search_path`), console names `console N`. The run pipeline order is parse → guard rails → parameters → execute (11j asks before 11f's confirmation so the guard sees the final text).

Not done: the chooser popup for nested subqueries (optional), per-console data-source selector, listing consoles in a Services window (there is none yet), a guard on closing a console, a separate Output tool window (Output is the last tab of the results area), `FileContext` default database.

Not verified: nothing was seen in a real window; the buttons and the click on an Output line forward to methods that the tests call directly.

## Implementation notes (leftovers)

Done: **Run inner query** (Ctrl/Cmd+Alt+I) runs the subquery or WITH body under the caret on its own, which covers the optional nested-statement chooser without a popup; closing a console that holds a script asks first (the draft is discarded on close); the Services window already lists each session's consoles by name (it existed before this phase's notes said otherwise); Output, Problems and Structure now share the results area as tabs.

Not done: a per-console *data source* selector. One workspace is one connection profile, so there is nothing to switch to until a workspace can hold several; the database and schema selectors exist. Output is a tab, not a separate tool window (there is no docking layer).

