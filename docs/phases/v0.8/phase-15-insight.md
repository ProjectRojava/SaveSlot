# Phase 15: v0.8 "Insight": language engine II, query performance, administration

| | |
|---|---|
| **Milestone** | v0.8.0 |
| **Depends on** | Phase 11 (language engine I), Phase 14 (DDL generator, DiffView text mode) |
| **Unblocks** | Phase 17 |
| **Size** | L |
| **Roadmap refs** | [§6.5 Language engine](../../roadmap-v1.md#65-sql-language-engine), [§7.5 ED](../../roadmap-v1.md#75-sql-editor-and-language-intelligence-ed), [§7.8 VZ](../../roadmap-v1.md#78-visualization-vz), [§7.11 AD](../../roadmap-v1.md#711-administration-and-monitoring-ad) |
| **Feature IDs** | ED-9–ED-13, ED-17, ED-19; NAV-3; RUN-4, RUN-10; VZ-3–VZ-6; AD-1–AD-7; IO-8; CU-7 |

## Goal

The editor catches mistakes before they reach the server and fixes them in one keystroke; renames ripple safely through scripts and the database; users can see *why* a query is slow and compare plans; DBAs get roles, grants, activity, locks, settings, and top statements without leaving SaveSlot.

## In scope

- Inspections framework + inspection set, quick fixes, code actions
- Refactorings (in-file and database object rename), find usages
- Live templates and postfix completion
- PL/pgSQL grammar and analysis; JSON language injection
- Inline results in editor; safe `EXPLAIN ANALYZE`
- Visual explain, plan compare, plan advice, CRDB DistSQL diagram
- Roles, grants, activity, locks, settings, top statements, maintenance actions
- CRDB backup/restore/import/export job UI
- Per-workspace-capable storage for code style, inspection profiles, templates, extractors

## Out of scope

- MySQL/MariaDB-specific inspections beyond the engine-agnostic set (Phase 16 enables those that apply)
- Routine debugger (DBG-1, Phase 17 stretch)

## Work breakdown

### 15.1 Decisions and spikes

- [ ] **ADR: inspection framework.** `Inspection { id, default_severity, applies_to(dialect), check(&StatementAnalysis) -> Vec<Diagnostic> }`; `Diagnostic { range, message, severity, fixes: Vec<QuickFixId> }`; inspection profiles (TOML) with per-id severity/on/off; suppression comment `-- saveslot:ignore <id>` for the next statement.
- [ ] **ADR: refactoring transaction model.** A refactoring produces a `WorkspaceEdit` (file edits + optional database DDL); previewed in a tree with per-item checkboxes; file edits are applied atomically (all or none); DDL opens in a console for execution with guard rails.
- [ ] **Spike S21: PL/pgSQL grammar.** Scope: declarations, assignments, control flow, `RAISE`, `RETURN [NEXT|QUERY]`, `PERFORM`, `EXECUTE … USING`, cursors, exception blocks, embedded SQL statements parsed by the SQL grammar with variables in scope.
- [ ] **Spike S22: plan formats.** Collect `EXPLAIN (FORMAT JSON)` and `EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON)` from PG 14–19; CRDB `EXPLAIN (VERBOSE)`, `EXPLAIN ANALYZE (VERBOSE)`, `EXPLAIN (DISTSQL)`, and `EXPLAIN ANALYZE (DEBUG)` text/JSON availability per version; SQLite `EXPLAIN QUERY PLAN`. Define the normalized `Plan` model.

### 15.2 Inspections (ED-9)

- [ ] Implement, each with positive/negative snapshot fixtures and a docs entry:
  - [ ] `UPDATE`/`DELETE` without `WHERE` (error severity on production tags)
  - [ ] Comparison type mismatch (e.g. `text = int` without cast, `uuid = text`)
  - [ ] `NOT IN (subquery)` where the subquery column is nullable
  - [ ] `= NULL` / `<> NULL`
  - [ ] Unused CTE, unused alias, unused parameter
  - [ ] `ORDER BY` in a subquery/CTE without `LIMIT` (redundant)
  - [ ] Implicit cross join (comma join without join predicate)
  - [ ] Column missing from `GROUP BY`
  - [ ] Function applied to an indexed column in `WHERE` (non-sargable), using model indexes
  - [ ] `SELECT *` in a view or `INSERT … SELECT *`
  - [ ] Deprecated or version-unsupported syntax for the connected server version
  - [ ] Constant condition (`WHERE 1 = 1` in DML on production tags is still "unbounded")
  - [ ] Unqualified object resolved via a non-first `search_path` schema (shadowing risk)
- [ ] Problems tool window: per-file and per-project scopes, grouping by inspection, navigate, fix.

### 15.3 Quick fixes and code actions (ED-10)

- [ ] `Alt+Enter` menu: qualify name, add alias, add/replace alias usages, add column to `GROUP BY`, wrap statement in `BEGIN … ROLLBACK` (try it), add `WHERE` stub, add explicit cast, replace `= NULL` with `IS NULL`, convert `NOT IN` to `NOT EXISTS`, create missing table/column (opens Phase 14 dialog pre-filled), suppress inspection.

### 15.4 Refactorings and find usages (ED-11, NAV-3)

- [ ] In-file: rename alias/CTE/parameter (inline rename with live preview); introduce alias; extract subquery to CTE; inline CTE; expand `*` to columns; collapse column list to `*` (when equal).
- [ ] Database object rename: generates `ALTER … RENAME` (Phase 14 generator), finds references in project files, open consoles, view definitions, and routine bodies (model sources); preview tree with each occurrence; dependent views/routines get `CREATE OR REPLACE` statements in the DDL part.
- [ ] Find usages (`Alt+F7`): for an object or column, across workspace files (indexed by Phase 17's file index; until then, open files and consoles), view and routine sources, and dependencies; results grouped by read/write usage in the Find tool window.

### 15.5 Templates and postfix (ED-12, ED-13, CU-7)

- [ ] Live templates with `$VAR$` placeholders, expressions (`tableName()`, `columnsOf(table)`, `date()`), contexts (statement start, expression, DDL); shipped set (`sel`, `selw`, `ins`, `upd`, `del`, `cte`, `exists`, `case`, `tx`); user templates editor.
- [ ] Postfix completion: `table.sel`, `table.count`, `expr.isnull`, `expr.cast`, `query.exists`.
- [ ] Storage: code style, inspection profiles, live templates, extractors each resolvable from user scope or workspace scope (workspace wins); workspace scope becomes reachable once Phase 17 lands, but the resolution code ships here.

### 15.6 PL/pgSQL and injections (ED-17, ED-19)

- [ ] PL/pgSQL parser (S21) invoked for `LANGUAGE plpgsql` bodies (in files and in the routine editor); variables, parameters, `NEW`/`OLD` in triggers, `FOUND`, record fields in scope for embedded SQL; completion, highlighting, unresolved-reference diagnostics, folding.
- [ ] Language injection: string literals passed to JSON operators/functions and `jsonpath` literals get JSON/JSONPath highlighting and validation.

### 15.7 Execution additions (RUN-4, RUN-10)

- [ ] Inline results: optional mode showing a compact result under the executed statement in the editor (first 10 rows, expand to tab).
- [ ] Safe `EXPLAIN ANALYZE`: for statements classified as writes, SaveSlot wraps in `BEGIN; EXPLAIN ANALYZE …; ROLLBACK;` automatically and labels the plan "Executed and rolled back"; refuses on non-transactional engines/statements with an explanation.

### 15.8 Query performance (VZ-3–VZ-6)

- [ ] Normalized `Plan { nodes: tree of PlanNode { op, relation, index, est_rows, actual_rows, loops, est_cost, actual_time, buffers, extra: map } }` with per-engine parsers (S22).
- [ ] Plan tool tab: tree table with columns (operation, relation, estimated vs actual rows with misestimate ratio, time self/total, buffers), heat coloring by self time; diagram mode (top-down boxes, edge thickness by rows); flame graph mode (by self time).
- [ ] Plan advice (VZ-5): seq scan on large table (by model row estimate) under selective filter, misestimate > 10×, sort/hash spilling to disk, nested loop with large outer, unused index candidates, `Rows Removed by Filter` large.
- [ ] Plan compare (VZ-4): two plans side by side, node matching by structure + relation, deltas highlighted; "Compare with previous run" button stores the last plan per statement hash.
- [ ] CRDB DistSQL (VZ-6): render the DistSQL diagram data (nodes per SQL instance, processors, streams) as a graph using `saveslot-diagram`; link-out only if the server returns a URL (no fetching).

### 15.9 Administration (AD-1–AD-7, IO-8)

- [ ] Roles (AD-1): explorer node per data source with roles, attributes, memberships (graph of `GRANT role TO role`), effective privileges on a selected object.
- [ ] Grants editor (AD-2): matrix of roles × privileges for an object or schema (incl. default privileges); edits produce `GRANT`/`REVOKE` preview; role create/alter dialog finished (stub from Phase 14).
- [ ] Activity (AD-3): auto-refreshing table (interval selectable, pause) from `pg_stat_activity` / CRDB `SHOW CLUSTER SESSIONS`/`QUERIES` / SQLite n/a; columns: pid/session, user, app, client, state, wait event, query (truncated, open in console), duration; actions cancel / terminate with confirmation and guard rails.
- [ ] Locks (AD-4): `pg_locks` joined with activity; blocking-chain tree (`pg_blocking_pids`); CRDB contention events where available.
- [ ] Settings (AD-5): `pg_settings` / CRDB cluster settings with source, unit, "changed from default" filter, description; read-only view (changing settings is a console action).
- [ ] Top statements (AD-6): `pg_stat_statements` if installed (explain how to enable otherwise), CRDB `crdb_internal.statement_statistics`; sort by total/mean time, calls, rows; click → open in console with explain.
- [ ] Maintenance (AD-7): `VACUUM [FULL|ANALYZE]`, `ANALYZE`, `REINDEX [CONCURRENTLY]`, `REFRESH MATERIALIZED VIEW [CONCURRENTLY]`, CRDB `SPLIT AT`/`SCATTER`; dialogs with options and SQL preview; run as background tasks.
- [ ] CRDB jobs (IO-8): `BACKUP`/`RESTORE`/`EXPORT`/`IMPORT INTO` dialogs (destinations as URIs typed by the user; credentials in URIs are treated as secrets and kept out of history); progress from `SHOW JOBS`; pause/resume/cancel.

## Acceptance criteria

1. Every inspection has ≥ 5 positive and ≥ 5 negative fixtures; zero false positives on the fixture project of 500 real-world-style files.
2. Renaming a table rewrites references in a 500-file fixture project, two views, and one function, with a correct preview; skipping an occurrence leaves it untouched.
3. `EXPLAIN ANALYZE` on an `UPDATE` leaves data unchanged (asserted by checksum before/after) and the plan view marks it as rolled back.
4. Visual explain renders plans from PG 14–19, both CRDB majors, and SQLite; a 500-node plan renders in < 300 ms.
5. Activity view shows a blocked query with its blocker; terminating the blocker (after confirmation) unblocks it.
6. PL/pgSQL: an unresolved variable in a function body is flagged with a correct position.

## Testing

- Inspection and quick-fix snapshot suites (`$0` fixtures with before/after).
- Refactoring tests over a generated workspace; atomicity test (a failing file write rolls back all edits).
- Plan parser tests over the S22 corpus (committed JSON/text fixtures per version).
- Integration: activity/locks with orchestrated blocking sessions; grants round trip; CRDB job UI against a local cluster with `nodelocal` storage.

## Risks

- **Inspection noise** erodes trust: ship conservative defaults, per-inspection toggles, suppression comments, and the zero-false-positive gate on the fixture project.
- **Plan format drift** across versions: parsers tolerate unknown fields (kept in `extra`); corpus updated per new server major.
- **Privileges:** admin views degrade gracefully with "insufficient privilege" messages instead of errors.

## Definition of done

Acceptance criteria green; `docs/user/inspections.md` generated from inspection metadata; `docs/user/query-performance.md` and `docs/user/administration.md` written.
