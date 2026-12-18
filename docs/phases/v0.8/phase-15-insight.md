# Phase 15: v0.8 "Insight": language engine II, query performance, administration

| | |
|---|---|
| **Milestone** | v0.8.0 |
| **Depends on** | Phase 11 (language engine), Phase 12 (`DiffView`, grid), Phase 13 (background tasks, extractors), Phase 14 (runner, generators, role stub, routine editor, `DiffView` text mode) |
| **Unblocks** | Phase 16 (inspections that apply to MySQL/MariaDB), Phase 17 (workspace scope, find usages through the file index), Phase 20 (inspections over LSP) |
| **Size** | XL |
| **Roadmap refs** | [§6.5 Language engine](../../roadmap.md#65-sql-language-engine), [§7.5 ED](../../roadmap.md#75-sql-editor-and-language-intelligence-ed), [§7.8 VZ](../../roadmap.md#78-visualization-vz), [§7.11 AD](../../roadmap.md#711-administration-and-monitoring-ad) |
| **Feature IDs** | ED-9–ED-13, ED-17, ED-19; NAV-3; RUN-4, RUN-10; VZ-3–VZ-6; AD-1–AD-7; IO-8; CU-7 |

## Goal

The editor catches mistakes before they reach the server and fixes them in one keystroke. Renames carry safely through scripts and the database. Users can see *why* a query is slow and compare two plans, and analysing a write never changes data. Roles, grants, activity, locks, settings, top statements and maintenance are available without leaving SaveSlot.

It rests on four pieces: one **inspection framework** in `saveslot-lang`, one **edit model** for refactorings (text edits plus optional DDL through the Phase 14 runner), one **normalised plan model** with a parser per engine, and **administration views** that branch on `Capabilities` and degrade gracefully without privileges.

## Starting point

What v0.7 leaves that this phase builds on:

- `saveslot-lang` reports syntax, unknown-relation, unknown-column and ambiguous-column diagnostics (`insight::diagnostics`). The console's **Problems** tab lists them. `FileContext` knows the `search_path`, but not the server version or the profile's tag.
- The GPUI Kit editor has a code actions menu (`CodeActionProvider`, spike S14), not wired yet. S14 was an API reading: inline blocks under a line, snippet placeholders and linked editing were not checked. `Alt+Enter` is free (`Ctrl/Cmd+Alt+Enter` commits).
- `Dialect::explain_sql` exists, but the app has no explain feature. `guard` classifies `EXPLAIN ANALYZE <write>` as a write.
- The schema runner (14b, ADR-059) runs statements inside a transaction, before or after it, or on their own; dialogs show the exact SQL and run it through the runner.
- Generators cover grants (14i) but not default privileges. The role dialog is a stub with no passwords (14k, `saveslot_schema::RoleDraft`).
- The routine editor (14j) compiles and runs routines with the SQL highlighter; PL/pgSQL bodies are opaque strings.
- CockroachDB jobs have a tab with pause, resume and cancel (`jobs_tab.rs`, `Capabilities::JOBS`).
- `saveslot-diagram` lays out ER scenes only (ADR-070); its layout is not a general graph layout.
- Consoles live in `saveslot.db` as drafts; they do not open or save `.sql` files. There are no workspaces until Phase 17.
- Code style is read from `code-style.toml` and extractors from `extractors/`, both in the config folder only.

## In scope

- An inspection framework with profiles and suppression; the inspection set; Problems grouped by inspection
- Quick fixes and code actions (`Alt+Enter`)
- In-file refactorings; find usages; database object rename with a preview of every file edit and every statement
- Live templates and postfix completion
- PL/pgSQL bodies: parsing, completion, highlighting, diagnostics; JSON and JSONPath inside string literals
- `EXPLAIN` and safe `EXPLAIN ANALYZE` in the console; inline results under a statement
- A plan view (tree, diagram, flame graph), plan advice, plan compare, the CockroachDB DistSQL diagram
- Roles, memberships and effective privileges; a grants editor with default privileges; the full role dialog
- Activity, locks, server settings, top statements; maintenance actions
- CockroachDB `BACKUP`, `RESTORE`, `EXPORT` and `IMPORT INTO` dialogs, with progress in the existing jobs tab
- Code style, inspection profiles, live templates and extractors read through one per-kind loader with an ordered list of scopes (only the user scope until Phase 17)

## Out of scope

- The workspace scope itself, project-wide Problems and the workspace file index (Phase 17). Here rename and find usages search open consoles, saved console drafts, the model's sources and a folder the user picks.
- MySQL/MariaDB inspections beyond the engine-agnostic set (Phase 16 enables those that apply)
- The routine debugger (DBG-1, Phase 17 stretch)
- Inlay hints: the editor has no hook for them (S14)
- Changing server settings from a form: the settings view is read-only, and changes are console statements
- Metrics over time (charts of activity or statement statistics); fetching anything from the network for plans (the DistSQL page is never opened automatically)
- Inspections and refactorings over LSP (Phase 20)

## Work breakdown

### 15.1 Decisions and spikes

- [ ] **ADR-073: inspections.**
  - `Inspection { id, title, default_severity, applies_to(dialect, capabilities), check(&StatementAnalysis, &Context) -> Vec<Finding> }`; a finding has a range, a message, a severity and the ids of its quick fixes.
  - Severity levels (error, warning, weak warning); what the production tag changes.
  - Inspection profiles as TOML (`inspections.toml`): severity per id, on or off.
  - Suppression: `-- saveslot:ignore <id>` for the next statement, and a file-level form.
  - Quick fixes are pure functions returning `TextEdit`s, or an action the app performs (opening a dialog).
  - The per-kind loader with ordered scopes (CU-7): user scope now, the workspace added in Phase 17 by appending a scope, not by changing callers.
- [ ] **ADR-074: edits and refactorings.**
  - A refactoring returns an edit set: text edits per document (console, saved draft or file) plus optional schema statements (ADR-059 type). Where the type lives, given that `saveslot-schema` depends on `saveslot-lang`.
  - The preview tree with a checkbox per item. File edits are applied all or none: written to temporary files, then renamed; a failure restores every file. DDL runs through the runner, never automatically.
  - What a rename does on each engine, checked by test on all three. PostgreSQL views and `BEGIN ATOMIC` bodies follow a rename by themselves; PL/pgSQL and string bodies do not. CockroachDB refuses to rename what a view depends on, so the views are dropped and recreated around it, as the diff engine does. SQLite rewrites views and triggers itself.
  - The search scope until Phase 17: open consoles, saved drafts, model sources and a chosen folder.
- [ ] **ADR-075: query plans.**
  - The normalised `Plan` model; where parsers, advice and node matching live (pure: `saveslot-core` or a new crate).
  - Safe `EXPLAIN ANALYZE`: what is wrapped and how (`BEGIN … ROLLBACK`, or a savepoint inside the user's open transaction); what is refused (engines without it, statements that cannot be rolled back); what the label says, including side effects a rollback does not undo (sequence values).
  - Read-only profiles refuse `EXPLAIN ANALYZE` of a write; production profiles confirm.
  - Plans can hold bound parameter values, so they are kept in memory per console and written only on the user's request (export).
  - Layout for plan diagrams: tree layout in the plan code, or `saveslot-diagram` generalised to graphs (an ADR-070 amendment).
- [ ] **Spike S21: PL/pgSQL grammar.** Declarations, assignments, control flow, `RAISE`, `RETURN [NEXT|QUERY]`, `PERFORM`, `EXECUTE … USING`, cursors, exception blocks, `GET DIAGNOSTICS`; embedded SQL parsed by the SQL grammar with variables in scope. Bodies in dollar quotes and in single-quoted strings (offsets mapped through `''`). The subset CockroachDB's supported versions accept.
- [ ] **Spike S22: plan formats.** `EXPLAIN (FORMAT JSON)` and `EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON)` on every supported PostgreSQL version; `EXPLAIN (GENERIC_PLAN)` where it exists; CockroachDB `EXPLAIN (VERBOSE)`, `EXPLAIN ANALYZE (VERBOSE)` and `EXPLAIN (DISTSQL)` on both majors, including whether the DistSQL diagram data can be decoded from the returned URL without fetching it; SQLite `EXPLAIN QUERY PLAN`. The corpus is committed as fixtures.
- [ ] **Spike S30: editor in a real window.** Blocks rendered under a line (inline results), snippet placeholders with tab stops (templates), linked editing (inline rename), and the code actions menu. For each: works, works with a SaveSlot overlay, or missing with the fallback (a dialog, a result tab).
- [ ] **Spike S31: administration catalogs.** PostgreSQL `pg_stat_activity`, `pg_locks`, `pg_blocking_pids`, `pg_settings`, `pg_stat_statements` and the privileges each needs (`pg_read_all_stats`, `pg_signal_backend`). CockroachDB sessions, queries, locks and contention (`crdb_internal` tables, `SHOW` statements), cluster settings, statement statistics, `CANCEL QUERY`/`SESSION`, `BACKUP`/`RESTORE`/`EXPORT`/`IMPORT INTO` options per major, and the privileges each needs (`VIEWACTIVITY`, `CANCELQUERY`, …).

### 15.2 Inspections (ED-9)

- [ ] **Framework** (ADR-073) in `saveslot-lang`. `FileContext` gains the server version and the profile's tag. Each inspection carries its metadata, and `docs/user/inspections.md` is generated from it (a test fails when the page is stale).
- [ ] **Set**, each with at least five positive and five negative fixtures:
  - `UPDATE`/`DELETE` without `WHERE`, or with one that is always true (`1 = 1`); an error on production profiles
  - Comparison type mismatch (`text = int` without a cast, `uuid = text`)
  - `NOT IN (subquery)` where the subquery column is nullable
  - `= NULL` / `<> NULL`
  - Unused CTE, unused alias
  - `ORDER BY` in a subquery or CTE without `LIMIT`
  - Implicit cross join (comma join without a join predicate)
  - Column missing from `GROUP BY`
  - A function applied to an indexed column in `WHERE` (non-sargable), from the model's index keys
  - `SELECT *` in a view definition or in `INSERT … SELECT`
  - Syntax the connected server version does not support, or has deprecated
  - An unqualified name resolved through a schema that is not first in `search_path` (shadowing risk)
  - PL/pgSQL: unused variable or parameter (with §15.5)
- [ ] **Problems:** the console's Problems tab groups by inspection and severity, navigates, and offers fixes. A settings page edits the inspection profile.

### 15.3 Quick fixes and code actions (ED-10)

- [ ] `Alt+Enter` menu: qualify a name, add an alias, add a column to `GROUP BY`, add a `WHERE` stub, add an explicit cast, replace `= NULL` with `IS NULL`, convert `NOT IN` to `NOT EXISTS`, wrap the statement in `BEGIN … ROLLBACK` (only when no transaction is open), create a missing table or column (opens the Phase 14 table dialog pre-filled), suppress the inspection.

### 15.4 Refactorings and find usages (ED-11, NAV-3)

- [ ] **In-file:** rename an alias, CTE or PL/pgSQL variable (inline, if S30 allows; a dialog otherwise); introduce alias; extract a subquery to a CTE; inline a CTE; expand `*` to columns; collapse a column list to `*` when it is equal.
- [ ] **Find usages** (`Alt+F7`) of an object or column: open consoles, saved drafts, view and routine sources (PL/pgSQL bodies parsed, §15.5), the dependencies, and an optional folder. Results grouped by read and write in a Find panel.
- [ ] **Database object rename:** `ALTER … RENAME` from the Phase 14 generator; references found as in find usages; dependent objects handled per engine (ADR-074). A preview tree lists every occurrence and statement; an unticked occurrence stays untouched. File edits apply all or none; the DDL runs through the runner with the usual confirmation.

### 15.5 Templates, postfix and settings scopes (ED-12, ED-13, CU-7)

- [ ] **Live templates** with `$VAR$` placeholders, expressions (`tableName()`, `columnsOf(table)`, `date()`) and contexts (statement start, expression, DDL). Shipped set: `sel`, `selw`, `ins`, `upd`, `del`, `cte`, `exists`, `case`, `tx`. A template editor for user templates.
- [ ] **Postfix completion:** `table.sel`, `table.count`, `expr.isnull`, `expr.cast`, `query.exists`.
- [ ] **Scopes:** code style, inspection profiles, live templates and extractors are read through the per-kind loader (ADR-073).

### 15.6 PL/pgSQL and injections (ED-17, ED-19)

- [ ] **PL/pgSQL** (S21) in `saveslot-sql` and `saveslot-lang`, for `LANGUAGE plpgsql` bodies and `DO` blocks in consoles and in the routine editor. Variables, parameters, `NEW`/`OLD` in triggers, `FOUND` and record fields are in scope for the embedded SQL. Completion, highlighting, unresolved-reference diagnostics at the right position, folding.
- [ ] **Injection:** string literals passed to JSON operators and functions, and `jsonpath` literals, get JSON or JSONPath highlighting and validation, on the dialects that have them.

### 15.7 Running and explaining (RUN-4, RUN-10)

- [ ] **Explain** and **Explain Analyze** on the statement at the caret, opening a plan tab.
- [ ] **Safe `EXPLAIN ANALYZE`** (ADR-075): a write is wrapped so it is rolled back, and the plan is labelled "Executed and rolled back". Refused, with the reason, on engines without it and for statements that cannot be rolled back. Cancel uses `cancel_until_idle`, and the rollback still runs.
- [ ] **Inline results:** an option to show a compact result under the executed statement (the first 10 rows, expandable to a tab), if S30 allows; otherwise this item is dropped from v0.8 and recorded.

### 15.8 Query performance (VZ-3–VZ-6)

- [ ] **Plan model** with a parser per engine (S22). Unknown fields are kept, not rejected.
- [ ] **Plan tab:** a tree table (operation, relation, estimated against actual rows with the misestimate ratio, self and total time, loops, buffers) coloured by self time; a diagram mode (boxes, edge thickness by rows); a flame graph by self time.
- [ ] **Advice** (VZ-5): sequential scan of a large table (by the model's row estimate) under a selective filter, misestimate over 10×, sort or hash spilling to disk, nested loop over a large outer input, many rows removed by a filter.
- [ ] **Compare** (VZ-4): two plans side by side, nodes matched by structure and relation, differences highlighted. **Compare with previous run** uses the last plan of the same statement in this console.
- [ ] **CockroachDB DistSQL** (VZ-6): nodes per SQL instance, processors and streams drawn as a graph. The server's URL can be copied or opened by the user, with a note that it shows the plan on an external site.

### 15.9 Administration (AD-1–AD-7, IO-8)

- [ ] **Roles** (AD-1): a Roles node per data source with attributes, memberships (a graph of `GRANT role TO role`) and the effective privileges of a role on a chosen object.
- [ ] **Grants editor** (AD-2): roles × privileges for an object or a schema, including default privileges (model, introspection, diff and DDL added for them); edits preview `GRANT`/`REVOKE` and run through the runner. The role dialog is finished, with passwords: never shown, never in history, sent as a pre-hashed verifier where the engine accepts one.
- [ ] **Activity** (AD-3): auto-refreshing (interval selectable, pause) on its own session. PID or session, user, application, client, state, wait event, query (truncated, opens in a console), duration. Cancel and terminate with confirmation; SaveSlot's own sessions are marked.
- [ ] **Locks** (AD-4): locks joined with activity and the blocking chain as a tree; CockroachDB contention where available (S31).
- [ ] **Settings** (AD-5): name, value, unit, source, description, and a "changed from default" filter. Read-only.
- [ ] **Top statements** (AD-6): `pg_stat_statements` when installed (otherwise how to enable it; SaveSlot never creates the extension), CockroachDB statement statistics. Sort by total or mean time, calls, rows; open in a console, explained with a generic plan where the server has one.
- [ ] **Maintenance** (AD-7): `VACUUM [FULL] [ANALYZE]`, `ANALYZE`, `REINDEX [CONCURRENTLY]`, `REFRESH MATERIALIZED VIEW [CONCURRENTLY]`, SQLite `VACUUM`/`ANALYZE`/`REINDEX`, CockroachDB `SPLIT AT` and `SCATTER`. Dialogs with options and the SQL; run through the runner (statements that cannot run in a transaction run on their own) as background tasks.
- [ ] **CockroachDB jobs** (IO-8): `BACKUP`, `RESTORE`, `EXPORT` and `IMPORT INTO` dialogs. Destinations are URIs typed by the user; credentials in them are masked in the preview and kept out of history and logs. Progress, pause, resume and cancel in the existing jobs tab.
- [ ] Every view degrades without privileges: it says which privilege is missing instead of failing.

## Acceptance criteria

1. Every inspection has at least five positive and five negative fixtures. The inspection gate set (≥ 500 files of realistic SQL against the seed schema, each expected finding annotated) reports no finding that is not annotated.
2. Renaming a table rewrites its references in a 500-file folder, the open consoles, two views and one PL/pgSQL function, with a correct preview, on PostgreSQL and CockroachDB (SQLite: folder, consoles and views). Unticking an occurrence leaves it untouched; a failing file write leaves every file as it was.
3. `EXPLAIN ANALYZE` of an `UPDATE` leaves the data unchanged (checksum before and after) on PostgreSQL and CockroachDB, outside and inside an open transaction, and the plan is marked as rolled back. Inside a transaction, the user's earlier changes are still there and still uncommitted.
4. The plan view renders plans from every supported PostgreSQL version (design §4.1), both CockroachDB majors and SQLite. A 500-node plan renders in under 300 ms, measured in a real window.
5. The activity view shows a blocked query with its blocker on PostgreSQL and CockroachDB; terminating the blocker after confirmation unblocks it.
6. An unresolved variable in a PL/pgSQL body is flagged at the right position, in a console and in the routine editor, for dollar-quoted and single-quoted bodies.
7. Granting and revoking through the grants editor, including default privileges, runs exactly the previewed SQL, and introspection afterwards shows the change. No role password appears in a preview, history, log or test output.
8. A CockroachDB `BACKUP` to `nodelocal` and a `RESTORE` round-trip a table, with progress in the jobs tab; no credential from a destination URI appears in history or logs.

## Testing

- **Snapshot:** each inspection and each quick fix (`$0` fixtures with before and after); plan parsers over the S22 corpus; generated DDL for roles, grants, default privileges, maintenance and CockroachDB jobs.
- **Property:** refactorings keep the statement's meaning (same analysis and result shape before and after); PL/pgSQL and JSON offsets stay on UTF-8 boundaries; plan parsers never panic on mutated input.
- **Unit:** rename edit sets over a generated folder, including all-or-none when a write fails; node matching for plan compare; advice rules on crafted plans; the scope loader.
- **Integration** on PostgreSQL, CockroachDB and SQLite where it applies: safe `EXPLAIN ANALYZE` (checksums); activity and locks with orchestrated blocking sessions; grants round trip; rename per engine; CockroachDB jobs against a local cluster with `nodelocal` storage.
- **UI:** previewed text equals executed text in every new dialog (fake session); read-only profiles refuse and production profiles confirm; views without privileges show the message, not an error.

## Subphases

This phase is too large for one change. It is implemented as the subphases below; each has its own checklist, tests and acceptance. The criteria above are met when all of them are done. Three tracks run side by side after the decisions: language, performance, administration.

| Subphase | Scope | Depends on | Size |
|---|---|---|---|
| [15a](phase-15a-spikes-and-adrs.md) | ADR-073 (inspections), ADR-074 (edits and refactorings), ADR-075 (query plans); spikes S21, S22, S30, S31 | Phases 11, 14 | M |
| [15b](phase-15b-inspection-framework.md) | Inspection framework, profiles, suppression, scope loader, Problems by inspection, gate set; first inspections | 15a | L |
| [15c](phase-15c-inspection-set.md) | The rest of the inspection set (ED-9) | 15b | L |
| [15d](phase-15d-quick-fixes.md) | Quick fixes and code actions (ED-10) | 15b, 15c | M |
| [15e](phase-15e-pl-pgsql.md) | PL/pgSQL bodies (ED-17) | 15a, 15b | L |
| [15f](phase-15f-json-injection.md) | JSON and JSONPath in string literals (ED-19) | 15b | M |
| [15g](phase-15g-in-file-refactorings.md) | In-file refactorings (ED-11) | 15a, 15e | L |
| [15h](phase-15h-find-usages-and-rename.md) | Find usages, database object rename (NAV-3, ED-11) | 15e, 15g | L |
| [15i](phase-15i-templates-and-postfix.md) | Live templates, postfix completion, settings scopes (ED-12, ED-13, CU-7) | 15b | M |
| [15j](phase-15j-plan-model.md) | Plan model, parsers, advice, node matching | 15a | L |
| [15k](phase-15k-explain-in-the-console.md) | Explain, safe `EXPLAIN ANALYZE`, plan tab (RUN-10, VZ-3, VZ-5) | 15j | L |
| [15l](phase-15l-plan-views-and-compare.md) | Plan diagram, flame graph, compare, DistSQL (VZ-3, VZ-4, VZ-6) | 15k | L |
| [15m](phase-15m-inline-results.md) | Inline results (RUN-4) | 15a (S30) | M |
| [15n](phase-15n-activity-and-locks.md) | Administration decisions; activity and locks (AD-3, AD-4) | 15a (S31) | L |
| [15o](phase-15o-settings-and-top-statements.md) | Server settings, top statements (AD-5, AD-6) | 15k, 15n | M |
| [15p](phase-15p-roles-and-grants.md) | Roles, grants editor, default privileges, role dialog (AD-1, AD-2) | 15n | L |
| [15q](phase-15q-maintenance.md) | Maintenance actions (AD-7) | 15n | M |
| [15r](phase-15r-cockroachdb-jobs.md) | CockroachDB backup, restore, export, import (IO-8) | 15n | M |
| [15s](phase-15s-pixel-themes.md) | Pixel themes (SaveSlot Pixel Dark and Light as the default look) | — | M |

Suggested order:

- **Language track:** 15a → 15b → 15c → 15d. 15e after 15b, then 15g → 15h. 15f and 15i any time after 15b.
- **Performance track:** 15j → 15k → 15l; 15m any time after 15a.
- **Administration track:** 15n → 15p, 15q and 15r in any order; 15o once 15k is done.

15b is the first change users see. Each user-visible subphase adds its own section to `docs/user/inspections.md` (generated), `docs/user/sql-editor.md`, `docs/user/query-performance.md` or `docs/user/administration.md`.

## Risks

- **Inspection noise** erodes trust: conservative defaults, per-inspection toggles, suppression comments, and the gate set (criterion 1) before an inspection is on by default.
- **Rename correctness** is safety-critical: every file edit and statement is previewed, file edits are all or none, DDL never runs automatically, and per-engine rename behaviour is tested, not assumed (ADR-074).
- **`EXPLAIN ANALYZE` runs the statement:** wrapped and rolled back, refused where it cannot be, and the side effects a rollback does not undo are named on the label.
- **Plan format drift** across versions: parsers keep unknown fields; the corpus grows with each new server major.
- **Editor hooks:** inline blocks, snippets and linked editing were never seen in a window (S14). S30 decides; inline results and inline rename have fallbacks.
- **Secrets:** role passwords and credentials in CockroachDB destination URIs must never reach a preview, history, log or test output.
- **Privileges:** administration views explain what is missing instead of failing.

## Definition of done

Acceptance criteria green; `docs/user/inspections.md` generated from inspection metadata; `docs/user/sql-editor.md` updated (fixes, refactorings, templates, PL/pgSQL, inline results); `docs/user/query-performance.md` and `docs/user/administration.md` written.
