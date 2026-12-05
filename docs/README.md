# SaveSlot documentation

This folder has the design and the phased plan that take SaveSlot from a counter demo to a **v0.1.0 beta** desktop client for **PostgreSQL** and **CockroachDB**, built with **[GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui)** (Zed's UI framework) and **[GPUI Kit](https://gpui-kit.com)** (formerly gpui-component).

## Start here

- **[Design document](design.md)**: goals, architecture, data access, execution model, editing safety, UI, security, testing, and release. [§5.4](design.md#54-why-gpui--gpui-kit) explains why GPUI was chosen.
- **[Road to v1.0.0](roadmap-v1.md)**: what comes after the beta. DataGrip-level feature parity for PostgreSQL, CockroachDB, SQLite, MySQL, and MariaDB, the architecture changes it needs (language engine, object model, typed values, IDE shell), and milestones v0.2 → v1.0.

## Implementation phases

| # | Phase | Size | Depends on | Outcome |
|---|---|---|---|---|
| 0 | [Foundations](phases/v0.1/phase-0-foundations.md) | M | — | Workspace, CI, test DBs, GPUI app shell, tokio bridge, spikes and ADRs |
| 1 | [Connection management](phases/v0.1/phase-1-connections.md) | L | 0 | Saved profiles, TLS, keychain, live sessions |
| 2 | [Schema browser](phases/v0.1/phase-2-schema-browser.md) | M | 1 | Database → schema → relation tree, workspace tabs |
| 3 | [Table data viewer](phases/v0.1/phase-3-table-data-viewer.md) | L | 2 | `DataTable` grid with paging, sort, filter, copy |
| 4 | [SQL editor](phases/v0.1/phase-4-sql-editor.md) | M | 2 | `Editor`-based scripts, results, cancel, transactions, history |
| 5 | [Table structure](phases/v0.1/phase-5-table-structure.md) | M | 2 | Columns, keys, indexes, DDL, row identity |
| 6 | [Data editing](phases/v0.1/phase-6-data-editing.md) | L | 3, 5 | Buffered edits, optimistic checks, CRDB retries |
| 7 | [Export and polish](phases/v0.1/phase-7-export-and-polish.md) | M | 3, 4 | Streaming CSV/JSON, settings, shortcuts, perf |
| 8 | [Beta hardening and release](phases/v0.1/phase-8-beta-release.md) | M | all | Test matrix, packaging, docs, `v0.1.0-beta.1` |

Sizes are relative (S < M < L < XL), not time estimates. They assume the Phase 0 spikes confirm GPUI Kit's `DataTable` and `Editor`; if a custom grid is needed, Phase 3 goes back to XL. Phases 3, 4, and 5 can run in parallel once Phase 2 lands.

## Road to v1.0.0 phases

One phase per milestone in the [v1.0 roadmap](roadmap-v1.md#12-milestones). Feature IDs (CN-3, ED-2, …) refer to the roadmap's [§7 feature tables](roadmap-v1.md#7-feature-specifications).

| # | Phase | Release | Size | Depends on | Outcome |
|---|---|---|---|---|---|
| 9 | [Connected](phases/v0.2/phase-9-connected.md) | v0.2 | L | 8 | SSH, proxies, cloud IAM, transaction modes, dockable IDE shell, background tasks, local SQLite store |
| 10 | [Object model](phases/v0.3/phase-10-object-model.md) | v0.3 | XL | 9 | Saved object model, full explorer, Search Everywhere, capability model, SQLite driver |
| 11 | [Language engine](phases/v0.4/phase-11-language-engine.md) | v0.4 | XL | 10 | Error-tolerant parser, schema-aware completion, formatter, diagnostics, production guard rails |
| 12 | [Grid Pro](phases/v0.5/phase-12-grid-pro.md) | v0.5 | L | 10, 11 | Typed values, keyset paging, FK navigation, aggregates, value editors, charts, maps |
| 13 | [Data movement](phases/v0.6/phase-13-data-movement.md) | v0.6 | L | 12 | Export formats and templates, import wizard, cross-source copy, dump/restore, data search |
| 14 | [Schema tooling](phases/v0.7/phase-14-schema-tooling.md) | v0.7 | XL | 11, 13 | Diff engine, modify dialogs, SQL generator, schema compare and migrations, ER diagrams |
| 15 | [Insight](phases/v0.8/phase-15-insight.md) | v0.8 | L | 14 | Inspections, quick fixes, refactorings, visual explain, roles, activity, locks |
| 16 | [MySQL and MariaDB](phases/v0.9/phase-16-mysql-mariadb.md) | v0.9 | L | 11 | Tier 2 support across every feature area |
| 17 | [Workspace and AI](phases/v0.9/phase-17-workspace-ai.md) | v0.9 | XL | 15 | Workspaces, local history, Git status, keymaps, themes, opt-in AI assistant, debugger (stretch) |
| 18 | [v1.0 release](phases/v1.0/phase-18-v1-release.md) | v1.0 | M | all | RC cycle, quality gates, signing, auto-update, docs site, stability promises |

Phase 16 can start once Phase 11 lands and run alongside Phases 12–15. It enables each MySQL/MariaDB feature area as the matching phase merges.

## Conventions

- Every phase file has the same sections: goal, scope, work breakdown (checklists), acceptance criteria, testing, risks, and definition of done.
- Decisions made during implementation go in `docs/decisions/ADR-NNN-title.md` (created in Phase 0). If a decision changes the design, update `design.md` in the same PR.
- Tick the checklist items in the phase files as work lands, so the plan doubles as a progress tracker.
