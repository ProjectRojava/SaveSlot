# SaveSlot documentation

This folder has the design and the phased plan that take SaveSlot from a counter demo to a **v0.1.0 beta** desktop client for **PostgreSQL** and **CockroachDB**, built with **[GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui)** (Zed's UI framework) and **[GPUI Kit](https://gpui-kit.com)** (formerly gpui-component).

## Start here

- **[Design document](design.md)**: goals, architecture, data access, execution model, editing safety, UI, security, testing, and release. [§5.4](design.md#54-why-gpui--gpui-kit) explains why GPUI was chosen.

## Implementation phases

| # | Phase | Size | Depends on | Outcome |
|---|---|---|---|---|
| 0 | [Foundations](phases/phase-0-foundations.md) | M | — | Workspace, CI, test DBs, GPUI app shell, tokio bridge, spikes and ADRs |
| 1 | [Connection management](phases/phase-1-connections.md) | L | 0 | Saved profiles, TLS, keychain, live sessions |
| 2 | [Schema browser](phases/phase-2-schema-browser.md) | M | 1 | Database → schema → relation tree, workspace tabs |
| 3 | [Table data viewer](phases/phase-3-table-data-viewer.md) | L | 2 | `DataTable` grid with paging, sort, filter, copy |
| 4 | [SQL editor](phases/phase-4-sql-editor.md) | M | 2 | `Editor`-based scripts, results, cancel, transactions, history |
| 5 | [Table structure](phases/phase-5-table-structure.md) | M | 2 | Columns, keys, indexes, DDL, row identity |
| 6 | [Data editing](phases/phase-6-data-editing.md) | L | 3, 5 | Buffered edits, optimistic checks, CRDB retries |
| 7 | [Export and polish](phases/phase-7-export-and-polish.md) | M | 3, 4 | Streaming CSV/JSON, settings, shortcuts, perf |
| 8 | [Beta hardening and release](phases/phase-8-beta-release.md) | M | all | Test matrix, packaging, docs, `v0.1.0-beta.1` |

Sizes are relative (S < M < L < XL), not time estimates. They assume the Phase 0 spikes confirm GPUI Kit's `DataTable` and `Editor`; if a custom grid is needed, Phase 3 goes back to XL. Phases 3, 4, and 5 can run in parallel once Phase 2 lands.

## Conventions

- Every phase file has the same sections: goal, scope, work breakdown (checklists), acceptance criteria, testing, risks, and definition of done.
- Decisions made during implementation go in `docs/decisions/ADR-NNN-title.md` (created in Phase 0). If a decision changes the design, update `design.md` in the same PR.
- Tick the checklist items in the phase files as work lands, so the plan doubles as a progress tracker.
