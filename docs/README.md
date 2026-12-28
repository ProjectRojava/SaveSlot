# SaveSlot documentation

This folder has the design and the phased plan that take SaveSlot from a counter demo to a **v0.1.0 beta** desktop client for **PostgreSQL** and **CockroachDB**, built with **[GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui)** (Zed's UI framework) and **[GPUI Kit](https://gpui-kit.com)** (formerly gpui-component).

## Start here

- **[Design document](design.md)**: goals, architecture, data access, execution model, editing safety, UI, security, testing, and release. [§5.4](design.md#54-why-gpui--gpui-kit) explains why GPUI was chosen.
- **[Road to v0.10](roadmap.md)**: what comes after the beta. DataGrip-level feature parity for PostgreSQL, CockroachDB, SQLite, MySQL, and MariaDB, the architecture changes it needs (language engine, object model, typed values, IDE shell), and milestones v0.2 → v0.10.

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

## Road to v0.10 phases

One phase per milestone in the [roadmap](roadmap.md#12-milestones). Feature IDs (CN-3, ED-2, …) refer to the roadmap's [§7 feature tables](roadmap.md#7-feature-specifications).

| # | Phase | Release | Size | Depends on | Outcome |
|---|---|---|---|---|---|
| 9 | [Connected](phases/v0.2/phase-9-connected.md) | v0.2 | L | 8 | SSH, proxies, cloud IAM, transaction modes, dockable IDE shell, background tasks, local SQLite store |
| 10 | [Object model](phases/v0.3/phase-10-object-model.md) | v0.3 | XL | 9 | Saved object model, full explorer, Search Everywhere, capability model, SQLite driver |
| 11 | [Language engine](phases/v0.4/phase-11-language-engine.md) | v0.4 | XL | 10 | Error-tolerant parser, schema-aware completion, formatter, diagnostics, production guard rails |
| 12 | [Grid Pro](phases/v0.5/phase-12-grid-pro.md) | v0.5 | L | 10, 11 | Typed values, keyset paging, FK navigation, aggregates, value editors, charts, maps |
| 13 | [Data movement](phases/v0.6/phase-13-data-movement.md) | v0.6 | L | 12 | Export formats and templates, import wizard, cross-source copy, dump/restore, data search |
| 14 | [Schema tooling](phases/v0.7/phase-14-schema-tooling.md) | v0.7 | XL | 10–13 | Diff engine, modify dialogs, SQL generator, schema compare and migrations, ER diagrams |
| 15 | [Insight](phases/v0.8/phase-15-insight.md) | v0.8 | XL | 14 | Inspections, quick fixes, refactorings, visual explain, roles, activity, locks |
| 16 | [MySQL and MariaDB](phases/v0.9/phase-16-mysql-mariadb.md) | v0.9 | L | 11 | Tier 2 support across every feature area |
| 17a–17e | [Workspace](phases/v0.9/phase-17-workspace.md) | v0.9 | L | 15 | Workspaces, files, search and bookmarks, local history, Git status |
| 17f–17l | [Workspace, continued](phases/v0.10/phase-18-release.md#before-the-freeze-phase-17f17l) | v0.10 | L | 17a–17e | DDL folders, run configurations, imports from other tools, keymaps, themes, external tools, recorded PL/pgSQL runs |
| 18 | [v0.10 release](phases/v0.10/phase-18-release.md) | v0.10 | M | all | Freeze, formats kept from here on, new server versions, performance and security checks, release candidate |

Phase 16 can start once Phase 11 lands and run alongside Phases 12–15. It enables each MySQL/MariaDB feature area as the matching phase merges.

## After v0.10 (drafts)

From the roadmap's [v0.11 sketch](roadmap.md#141-v011-reach-sketch) and [v0.12 sketch](roadmap.md#142-v012-real-servers-sketch). Drafts: each release's phases are revised at the feature freeze of the one before, when the carry-over is known.

| # | Phase | Release | Size | Depends on | Outcome |
|---|---|---|---|---|---|
| 19 | [DuckDB](phases/v0.11/phase-19-duckdb.md) | v0.11 | L | 18 | DuckDB at Tier 2; Parquet, CSV and JSON files queried in place |
| 20 | [Language server](phases/v0.11/phase-20-language-server.md) | v0.11 | L | 18 | `saveslot-lsp`: completion, diagnostics and formatting in other editors, read-only from the cached models |
| 21 | [Carry-over, field fixes and release](phases/v0.11/phase-21-carry-over-and-release.md) | v0.11 | M | 18, 19, 20 | Faster CSV imports first; what slipped from v0.10, fixes users report, v0.11.0 release |
| 22 | [Real servers](phases/v0.12/phase-22-real-servers.md) | v0.12 | XL | 21 | SSH tunnels, cloud sign-in, a live overview of the server over time |

Parked plans, not scheduled for any release: [AI assistant](phases/later/ai-assistant.md).

## Conventions

- Every phase file has the same sections: goal, scope, work breakdown (checklists), acceptance criteria, testing, risks, and definition of done.
- Decisions made during implementation go in `docs/decisions/ADR-NNN-title.md` (created in Phase 0). If a decision changes the design, update `design.md` in the same PR.
- Tick the checklist items in the phase files as work lands, so the plan doubles as a progress tracker.
