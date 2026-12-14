# Phase 15a: Spikes and decisions

| | |
|---|---|
| **Parent** | [Phase 15](phase-15-insight.md) §15.1 |
| **Depends on** | Phases 11, 14 |
| **Unblocks** | 15b (ADR-073), 15e (S21), 15g and 15h (ADR-074, S30), 15i (S30), 15j (ADR-075, S22), 15m (S30), 15n (S31) |
| **Size** | M |

## Goal

Settle how inspections and their fixes are shaped, how a refactoring edits files and the database, what the plan model is and how `EXPLAIN ANALYZE` stays safe, and what the editor and the servers actually offer for the rest of the phase. No product code ships here.

## Work

- [ ] **ADR-073: inspections.**
  - The `Inspection` shape: stable id, title, default severity, which dialects and `Capabilities` it applies to, and a check over one `StatementAnalysis` plus a context (model snapshot, server version, the profile's tag). Inspections are pure and live in `saveslot-lang`.
  - A finding: range, message, severity, and the ids of the fixes that apply.
  - Severity levels (error, warning, weak warning) and how they map onto the editor's diagnostic severities; what the production tag raises.
  - Inspection profiles: `inspections.toml`, severity and on/off per id; unknown ids are reported, not fatal.
  - Suppression: `-- saveslot:ignore <id>[, <id>]` silences the next statement; `-- saveslot:ignore-file <id>` the whole console or file. A suppression that silences nothing is itself reported (weak warning).
  - Quick fixes: a pure function from the analysis to `TextEdit`s, or a request the app carries out (open the table dialog pre-filled).
  - **The scope loader (CU-7):** one loader per kind (code style, inspection profiles, live templates, extractors) over an ordered list of scopes, the last one winning per key. v0.8 has one scope, the user's config folder; Phase 17 appends the workspace. No workspace code ships here.
  - The cost budget: all inspections on a statement stay within the analysis budget of Phase 11 (they run on the same background pass).
- [ ] **ADR-074: edits and refactorings.**
  - An edit set: text edits per document (open console, saved draft, file on disk) plus optional schema statements of the ADR-059 type. Where the type lives: `saveslot-schema` depends on `saveslot-lang`, so the set is assembled in the app, or the type sits in `saveslot-core`.
  - Preview: a tree with a checkbox per occurrence and per statement; unticking keeps that occurrence as it is.
  - Applying file edits all or none: every file is written to a temporary file next to it, then all are renamed; if any step fails, the files already replaced are restored and the user is told which file failed. A file changed on disk since the search is refused, not overwritten.
  - Consoles and drafts are edited in memory, as one undo step per console.
  - DDL never runs from the refactoring: it goes through the runner with its confirmation, or opens in a console.
  - Rename per engine, each checked by an integration test, not assumed:
    - PostgreSQL: views, rules and `BEGIN ATOMIC` bodies are bound by OID and follow the rename; PL/pgSQL and string bodies do not and are rewritten with `CREATE OR REPLACE`.
    - CockroachDB: renaming a table or column a view depends on is refused, so dependent views are dropped and recreated around the rename, ordered as the diff engine orders them (ADR-058).
    - SQLite: `ALTER TABLE … RENAME` rewrites views and triggers itself.
  - The search scope until Phase 17: open consoles, saved drafts, the model's view and routine sources, and a folder the user chooses (read on a background thread). Phase 17 replaces the folder with the workspace index.
- [ ] **ADR-075: query plans.**
  - The normalised model: `Plan { root, totals, engine, analyzed }`, `PlanNode { op, relation, index, est_rows, actual_rows, loops, est_cost, actual_time, buffers, children, extra }`. Unknown fields go to `extra`.
  - Where parsers, advice and node matching live: pure code, in `saveslot-core::plan` or a new crate. A new crate needs CLAUDE.md and `check-deps.sh` updates.
  - **Safe `EXPLAIN ANALYZE`:**
    - Outside a transaction: `BEGIN; EXPLAIN ANALYZE …; ROLLBACK`.
    - Inside the user's open transaction: a savepoint, rolled back to after the plan (needs `Capabilities::SAVEPOINTS`), so the user's earlier work stays and stays uncommitted.
    - Refused, with the reason: engines without `EXPLAIN ANALYZE` (SQLite), statements that cannot run in a transaction, statements that end or open one, and anything the guard classes as DDL.
    - The label: "Executed and rolled back", naming what a rollback does not undo (sequence values, effects outside the database).
    - Read-only profiles refuse `EXPLAIN ANALYZE` of a write; production profiles confirm like any write; plain `EXPLAIN` is a read.
    - A lost connection before `ROLLBACK` changes nothing: the server rolls back.
  - New `Capabilities` flags for the plan features that differ by engine (`EXPLAIN ANALYZE`, the DistSQL diagram).
  - Plans may contain bound parameter values, so they stay in memory with the console; saving one is an explicit export.
  - Plan diagrams: a tree layout in the plan code, or `saveslot-diagram` generalised from ER scenes to graphs (an amendment to ADR-070). DistSQL graphs are not trees, so the choice covers them too.
- [ ] **Spike S21: PL/pgSQL grammar.**
  - Declarations (`%TYPE`, `%ROWTYPE`, `ALIAS FOR`, `CONSTANT`, defaults), assignments, `IF`/`CASE`/loops/`EXIT`/`CONTINUE`, `RAISE`, `RETURN [NEXT|QUERY]`, `PERFORM`, `EXECUTE … USING`, cursors, exception blocks, `GET [STACKED] DIAGNOSTICS`, nested blocks and labels.
  - Embedded SQL handed to the SQL grammar with the block's variables in scope; `INTO` targets.
  - Offsets: bodies in dollar quotes and in single-quoted strings (with `''`), mapped back to the file; the mapping is property-tested on UTF-8.
  - The subset each supported CockroachDB major accepts, for the version inspection.
  - Where the grammar lives: `saveslot-sql` (a second entry point into the same CST) is the proposal.
- [ ] **Spike S22: plan formats.**
  - PostgreSQL, every supported version (design §4.1): `EXPLAIN (FORMAT JSON)`, `EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON)`, `EXPLAIN (GENERIC_PLAN)` where it exists, and plans with parallel workers, CTEs, subplans, `InitPlan`s and partitions.
  - CockroachDB, both majors: `EXPLAIN (VERBOSE)`, `EXPLAIN ANALYZE (VERBOSE)`, `EXPLAIN (DISTSQL)`; whether the diagram data can be decoded from the returned URL locally, without fetching it; JSON availability.
  - SQLite: `EXPLAIN QUERY PLAN`.
  - The corpus is committed as fixtures per engine and version; a 500-node plan is generated or collected for the performance criterion.
- [ ] **Spike S30: editor in a real window.** On GPUI Kit `=0.12.0`, in a real window:
  - Blocks drawn under a line that move with the text (inline results, 15m).
  - Snippet placeholders with tab stops and mirrored values (templates, 15i).
  - Linked editing of several ranges at once (inline rename, 15g).
  - The code actions menu on `Alt+Enter` (15d), checking `Alt+Enter` against the app keymap and the platform.
  - For each: works, works with a SaveSlot overlay, or missing, with the fallback (result tab, plain insertion, rename dialog). The upstream asks are recorded.
- [ ] **Spike S31: administration catalogs.**
  - PostgreSQL: `pg_stat_activity`, `pg_locks` with `pg_blocking_pids`, `pg_settings`, `pg_stat_statements` (columns per version), `pg_cancel_backend`/`pg_terminate_backend`, and the privileges each needs (`pg_read_all_stats`, `pg_signal_backend`, `pg_read_all_settings`); what a non-superuser sees.
  - CockroachDB, both majors: sessions and queries (`SHOW CLUSTER SESSIONS`/`QUERIES` against `crdb_internal`), locks and contention, cluster settings, statement statistics, `CANCEL QUERY`/`CANCEL SESSION`; `BACKUP`, `RESTORE`, `EXPORT` and `IMPORT INTO` options and which are deprecated; the privileges each needs (`VIEWACTIVITY`, `VIEWACTIVITYREDACTED`, `CANCELQUERY`, `VIEWCLUSTERSETTING`, …).
  - How each is filtered cheaply on CockroachDB (CLAUDE.md: filter by id, not by name).
- [ ] Record new spikes in `docs/decisions/spikes.md` (S21, S22, S30, S31) and set the next free ADR number in CLAUDE.md.

## Tests

- None beyond the spike harnesses (in `spikes/`, outside the workspace). The S22 corpus is committed as fixtures for 15j.

## Acceptance

1. `docs/decisions/spikes.md` has S21, S22, S30 and S31 with results, the machine, and go / limit / fallback.
2. ADR-073, ADR-074 and ADR-075 are written; CLAUDE.md and `check-deps.sh` match them (crate placement).

## Definition of done

15b, 15e, 15g, 15j, 15m and 15n can start without open questions about inspection shape, edit sets and their safety, rename behaviour per engine, the plan model, the editor hooks or the administration catalogs.
