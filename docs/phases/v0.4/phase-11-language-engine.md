# Phase 11: v0.4 "Language": SQL language engine I

| | |
|---|---|
| **Status** | Complete (released in v0.4.0, 2026-12-10); open items carried over below |
| **Milestone** | v0.4.0 |
| **Depends on** | Phase 10 (object model, capabilities) |
| **Unblocks** | Phase 12, Phase 14, Phase 15; Phase 16 (MySQL/MariaDB) |
| **Size** | XL |
| **Roadmap refs** | [§6.5 Language engine](../../roadmap-v1.md#65-sql-language-engine), [§7.5 ED](../../roadmap-v1.md#75-sql-editor-and-language-intelligence-ed), [§7.6 RUN](../../roadmap-v1.md#76-query-execution-and-results-run), [§8 Safety](../../roadmap-v1.md#8-security-privacy-and-safety) |
| **Feature IDs** | ED-1–ED-8, ED-14–ED-16, ED-18; NAV-2; RUN-1–RUN-3; CN-17 |

## Goal

The SQL editor understands SQL. A resilient parser produces a lossless syntax tree for PostgreSQL, CockroachDB, and SQLite; a semantic layer resolves names against the object model. On top of that: semantic highlighting, schema-aware completion, FK-based join completion, formatting, query parameters, first diagnostics, go-to-declaration, and production guard rails driven by statement classification.

## In scope

- `saveslot-sql`: lexer, event-based parser, `rowan` CST, dialects PG / CRDB / SQLite, opaque-statement fallback
- `saveslot-lang`: scopes, resolution, basic types, `Analysis` API, completion, diagnostics part 1, formatter, parameters
- Editor integration in GPUI Kit `Editor` (completion popup, hover, diagnostics, inlay hints, folding, multi-cursor, extend selection)
- Consoles and result tabs with pinning; Output tool window
- Statement classification → guard rails and read-only second layer
- Parser corpus CI with `pg_query` oracle; fuzzing

## Out of scope

- Inspections beyond syntax/unresolved/ambiguous, quick fixes, refactorings, live templates, PL/pgSQL bodies (Phase 15)
- MySQL/MariaDB grammar (Phase 16, which can start as soon as this phase lands)
- Find usages (Phase 15)

## Work breakdown

### 11.1 Spikes and decisions (do first)

- [x] **Spike S14: GPUI Kit `Editor` IDE hooks.** For each, demonstrate or document the gap: completion menu with custom items (icon, detail, documentation side panel), hover popover, diagnostic underlines with severity and message, inlay hints, code actions menu (needed in Phase 15), multi-cursor and column selection, folding ranges, programmatic selection set (for extend selection), semantic token coloring on top of tree-sitter. **Go/no-go gate:** if more than two hooks are missing and upstream won't take them in time, write the fallback plan (SaveSlot-owned editor element on GPUI Kit text primitives) and re-size this phase before continuing.
- [x] **ADR: parser architecture.** Hand-written recursive descent emitting `Start/Token/Finish/Error` events into `rowan`; `SyntaxKind` enum shared across dialects; dialect differences as parser feature flags + keyword tables.
- [x] **ADR: highlighting source.** Semantic tokens from `saveslot-lang` replace tree-sitter highlighting for SQL (tree-sitter kept for other languages: JSON, Markdown).
- [x] **ADR: formatter style model.** Settings keys and defaults (`code-style.toml`).

### 11.2 Lexer and parser (`saveslot-sql`)

- [x] Lexer covering all PG lexical rules (from v0.1's splitter lexer, extended): numeric literals incl. `1_000`, `0x`/`0o`/`0b`, bit strings, `U&''` and `U&""` with `UESCAPE`, operators (multi-char and custom), positional `$1`, parameter patterns (`:name`, `?`, `${var}`) as dialect-configurable tokens, psql meta-commands (`\set`, `\gexec`) recognized as their own token so scripts copied from psql don't break the parser.
- [x] Grammar coverage, staged; each item lands with corpus tests:
  - [x] Statement framing and opaque fallback (every statement becomes either a known node or `OPAQUE_STMT`)
  - [x] `SELECT`: CTEs (recursive, `MATERIALIZED`), DISTINCT ON, joins of all kinds incl. `LATERAL`, `USING`, `NATURAL`, subqueries, set ops, `GROUP BY` (`ROLLUP`, `CUBE`, `GROUPING SETS`), `HAVING`, windows (`OVER`, `WINDOW`, frames), `ORDER BY … NULLS`, `LIMIT/OFFSET/FETCH`, `FOR UPDATE/SHARE`, `VALUES`, `TABLE x`
  - [x] Expressions: precedence per PG docs, casts (`::`, `CAST`), `CASE`, `ARRAY[]`, row constructors, subscripts and slices, field selection, `IS [NOT] DISTINCT FROM`, `BETWEEN SYMMETRIC`, `ANY/ALL/SOME`, `EXISTS`, `COLLATE`, `AT TIME ZONE`, function calls with named args, `FILTER`, `WITHIN GROUP`, `VARIADIC`
  - [x] DML: `INSERT` (`ON CONFLICT`, `OVERRIDING`, `DEFAULT VALUES`), `UPDATE … FROM`, `DELETE … USING`, `MERGE`, `RETURNING`; CRDB `UPSERT`
  - [x] DDL: `CREATE/ALTER/DROP` for table, view, materialized view, index, sequence, schema, type, domain, function/procedure (body as opaque string until Phase 15), trigger, extension; `COMMENT ON`; `GRANT/REVOKE`; `TRUNCATE`
  - [x] Transaction and session: `BEGIN/START`, `COMMIT`, `ROLLBACK [TO]`, `SAVEPOINT`, `SET`, `RESET`, `SHOW`
  - [x] CRDB: `AS OF SYSTEM TIME`, `SHOW …` family, hash-sharded and inverted index syntax, `ALTER … CONFIGURE ZONE`, regions, `CREATE CHANGEFEED`, `BACKUP/RESTORE`, `@index` hints
  - [x] SQLite: `PRAGMA`, `ATTACH/DETACH`, `INSERT OR …`, `WITHOUT ROWID`, `STRICT`, `ROWID` aliases, `IIF`, `GLOB`
- [x] Error recovery: synchronize on statement boundaries and clause keywords; missing-token insertion for `)` and identifiers at EOF; `ERROR` nodes never swallow the next statement.
- [x] Typed AST layer over the CST (`ast::SelectStmt`, `ast::TableRef`, …) generated or hand-written, as rust-analyzer does.
- [x] Replace the v0.1 splitter: statement ranges come from the parser; keep the splitter's tests as regression tests.

### 11.3 Semantic layer (`saveslot-lang`)

- [x] `Analysis::new(file_text, dialect, model_snapshot: Arc<ModelSnapshot>, file_context { search_path, default_database })`.
- [x] Script pre-pass: `SET search_path`, `CREATE TEMP TABLE`/`CREATE TABLE` earlier in the file (added as *local* objects), `\set` variables.
- [x] Scopes: per query block; CTE scope visible to later CTEs and the main query; `LATERAL` visibility; correlated subqueries see outer scopes; derived table and CTE column lists (explicit or inferred from select items); `USING`/`NATURAL` merged columns.
- [x] Resolution: names → `Resolved::{Object(ObjectId), Column(ObjectId, col), CteColumn, Alias, Local, Unknown, Ambiguous(Vec<…>)}`, honoring dialect case folding and quoting.
- [x] Types (basic): column types from the model; literal types; casts; function return types from the model's routine catalog with arity/category overload resolution; operators on known types; unknown → `Unknown` (never an error by itself).
- [x] Statement classification: `Read | Write { bounded: bool } | Ddl | Transaction | Session | Unknown` (Unknown counts as Write for safety).

### 11.4 IDE features

- [x] **Semantic highlighting (ED-1):** tokens for table, view, column, alias, CTE, function, parameter, keyword, unresolved (dimmed + wavy), local object.
- [x] **Completion (ED-2–ED-4):** position-aware keyword sets; objects with schema qualification when not on `search_path`; columns of tables in scope (prefixed by alias when ambiguous); CTE columns; functions with signature detail; `*` expansion item; `INSERT INTO t (` column list and matching `VALUES (` placeholders; `GROUP BY` completion of non-aggregated select items; join conditions from FKs (`ON` after a join → `c.id = o.customer_id`), and whole join clauses after `JOIN` (`customers c ON c.id = o.customer_id`).
- [x] Ranking: scope locality > type compatibility > frequency of use (from history) > alphabetical.
- [x] **Parameter info and inlay hints (ED-5):** signature popup while inside a call; column-name hints in `INSERT … VALUES` rows (toggle).
- [x] **Formatter (ED-6):** CST-based, comment-preserving, idempotent. Style keys: keyword case, identifier case (only unquoted), function name case, indent size, comma position (leading/trailing), `AND`/`OR` placement, max line width, align aliases, align `=` in `SET`, wrap rules per clause, blank lines between statements. Format selection or file; `code-style.toml` per user (workspace scope in Phase 17).
- [x] **Query parameters (ED-7):** detect parameters by configured patterns; on run, a dialog lists them with type (inferred where possible), value, `NULL` toggle, and history of previous values per file; values bound as parameters, never interpolated (for `${var}` text substitution patterns, the dialog shows the final SQL before running).
- [x] **Diagnostics part 1 (ED-8):** syntax errors (from `ERROR` nodes, with expected-token hints), unresolved object, unresolved column, ambiguous column. Debounced 100 ms; shown in gutter, underline, and Problems tool window (new).
- [x] **Go to declaration (NAV-2):** alias/CTE → definition in file; object → explorer node or source tab; column → table column node.
- [x] **Quick doc in the editor:** `Ctrl+Q` / hover uses the Phase 10 quick-doc popover.
- [ ] **Editing (ED-14, ED-15, ED-18):** multi-cursor and column selection (per S14); folding for statements, CTEs, parenthesized subqueries, dollar-quoted bodies; extend/shrink selection by CST node (`Ctrl+W` / `Ctrl+Shift+W`); toggle line/block comment; duplicate line; move statement up/down; case conversion; join lines. *Open: multi-cursor and column selection were never checked against S14; everything else here is done.*
- [x] **Structure tool window:** outline of statements → CTEs → subqueries, click to navigate.

### 11.5 Execution UX (ED-16, RUN-1–RUN-3)

- [x] Run at caret: parser statement containing the caret (no `;` required); if the caret is between statements, the previous one; option to show a statement chooser when ambiguous (DataGrip-like "outer/inner statement" popup for nested subqueries).
- [ ] Per-console data source, database, and schema selectors in the editor toolbar; changing schema issues `SET search_path` on the session and updates the analysis context. *Open: the database and schema selectors exist; a data-source selector waits until a workspace can hold more than one profile.*
- [x] Consoles: unlimited per data source, auto-named `console 1…`, persisted via Phase 9 drafts; listed in Services.
- [x] Result tabs: one per row-returning statement; pin (`📌`) keeps a tab, next run opens a new one; close others; rename.
- [x] Output tool window: timeline of executed statements (time, duration, rows, outcome), notices and warnings, errors with click-to-source (jumps to the statement and error position).

### 11.6 Guard rails and read-only (CN-17, TX-7 second layer)

- [x] Before running on a production-tagged data source, classify each statement. `Write { bounded: false }` (no `WHERE`, or `WHERE true`-like constant), `Ddl`, `TRUNCATE`, `DROP`, and `Unknown` → confirmation dialog showing the statement, the data source name and color, and "Run" / "Cancel"; optional "Run in transaction and roll back" (dry run that shows affected row counts).
- [x] Rule set in settings (per environment tag): which classes confirm, which are blocked.
- [x] Read-only profiles: writes are blocked by classification before reaching the server (server enforcement stays as the first layer).
- [x] After DDL, the classification's target objects drive precise model invalidation (replacing Phase 10's whole-database fallback).

### 11.7 Corpus, fuzzing, benchmarks

- [x] `crates/saveslot-sql/corpus/`: scripts to fetch the PostgreSQL regression `.sql` files, CockroachDB logic tests (statement extraction), and SQLite test SQL at pinned versions (not committed; cached in CI).
- [ ] Oracle job (PG only): `pg_query` (dev-dependency in a separate test crate) vs `saveslot-sql` on statement boundaries and top-level statement kind. Report agreement %; threshold ≥ 99% boundaries, ≥ 95% known-node kinds by end of phase. Track the numbers in `docs/metrics/parser.md`. *Open: no `pg_query` oracle yet (needs libpg_query and clang); moved to a later phase.*
- [ ] Fuzz targets: lexer, parser (no panic, every byte in the tree), formatter (idempotence; token stream preserved modulo whitespace and keyword case). *Open: the targets exist and run nightly in CI, but the 24 CPU-hour target of criterion 3 is not met yet.*
- [x] Benchmarks (`criterion`): parse 50k-line file; analysis of a 200-line statement against the 10k-table model; completion latency.

## Acceptance criteria

1. Completion in `SELECT | FROM orders o JOIN customers c ON |` offers `o.*`/`c.*` columns and the FK join condition, within 50 ms p95 against the 10k-table fixture.
2. Typing `SELECT u. FROM users u` mid-edit still highlights, completes `u.` columns, and reports exactly one syntax error.
3. Parser corpus thresholds met; fuzzers ran ≥ 24 CPU-hours with no open crash.
4. Formatter is idempotent on the whole corpus and preserves every comment.
5. Unresolved and ambiguous column diagnostics match a 200-case snapshot suite with no false positives on the fixture schema.
6. On a production-tagged data source, `DELETE FROM orders` asks for confirmation; `DELETE FROM orders WHERE id = 1` does not; the dry run reports the row count and leaves data unchanged.
7. Parameters: `SELECT * FROM t WHERE id = :id` prompts, remembers the last value, and binds it as a parameter (verified in server logs).
8. Ctrl+Click on a table opens it in the explorer; on an alias jumps to its definition.

## Testing

- Parser: corpus, per-feature unit tests, CST snapshots, error-recovery cases (`tests/recovery/*.sql` with expected trees).
- Semantic: resolution snapshots for scoping edge cases (correlated subqueries, `LATERAL`, recursive CTE, `USING`, shadowing, quoted vs unquoted, search_path order).
- Completion: snapshot of the top 10 items at marked caret positions (`$0` marker fixtures).
- Formatter: style-matrix snapshots; idempotence property test.
- UI: run-at-caret selection, pinning, guard-rail dialog flow, parameter dialog.

## Risks

- **S14 fails** (Editor lacks hooks): the biggest risk to the roadmap (roadmap V2). Stop and re-plan; do not build features on workarounds that block Phase 15.
- **Grammar long tail:** opaque fallback means incomplete coverage degrades features, never execution. Prioritize by frequency in real-world SQL (query history from dogfooding, opt-in and local only).
- **Performance on huge files:** analysis is per statement; parsing is linear; benchmark gates catch regressions.

## Definition of done

Acceptance criteria green; corpus metrics recorded; ADRs merged; `docs/user/editor.md` (completion, formatting, parameters, guard rails) written; roadmap §6.5 updated with any design changes from S14.

## Completion

Phase 11 shipped in v0.4.0. Items marked *Open* above move to a later phase:

- Multi-cursor and column selection checks against S14; gutter marks for diagnostics; Fluent strings for the new editor labels.
- A per-console data-source selector (needs workspaces with several profiles).
- Criterion 3 and 4 on the external corpus: the corpus was never fetched, there is no `pg_query` oracle, and the fuzzers have not reached 24 CPU-hours.
- Problems, Structure and Output are tabs in the results area, not separate tool windows (there is no docking layer).

Not verified: the editor and execution features were tested through the tab's methods and providers; none of them was checked by hand in a real window.

## Subphases

This phase is too large for one change. It is implemented as the subphases below; each has its own checklist, tests and acceptance. The criteria above are met when all of them are done.

| Subphase | Scope | Depends on | Size |
|---|---|---|---|
| [11a](phase-11a-spikes-and-adrs.md) | Spike S14, ADRs (parser, highlighting, formatter) | Phase 10 | M |
| [11b](phase-11b-lexer-and-cst.md) | `saveslot-sql` crate: lexer, CST, statement framing, splitter replacement | 11a | L |
| [11c](phase-11c-parser-select-and-expressions.md) | Parser: SELECT, expressions, edit-state recovery | 11b | L |
| [11d](phase-11d-parser-statements-and-dialects.md) | Parser: DML, DDL, session, CRDB and SQLite | 11c | L |
| [11e](phase-11e-semantic-core.md) | `saveslot-lang`: scopes, resolution, types, classification | 11c, 11d | L |
| [11f](phase-11f-guard-rails.md) | Guard rails, dry run, read-only second layer | 11e | M |
| [11g](phase-11g-completion.md) | Completion, join completion, ranking, parameter info | 11e | L |
| [11h](phase-11h-diagnostics-and-highlighting.md) | Semantic tokens, diagnostics, go to declaration | 11e | M |
| [11i](phase-11i-formatter.md) | Formatter and `code-style.toml` | 11c, 11d | L |
| [11j](phase-11j-query-parameters.md) | Query parameters | 11b, 11e | M |
| [11k](phase-11k-editor-integration.md) | Editor wiring, editing commands, Problems and Structure windows | 11a, 11g, 11h, 11i | XL |
| [11l](phase-11l-execution-ux.md) | Run at caret, consoles, result tabs, Output window | 11b, 11e, 11k | L |
| [11m](phase-11m-corpus-fuzz-benchmarks.md) | Corpus, oracle, fuzzing, benchmarks | 11d (11i for formatter) | M |

Suggested order: 11a → 11b → 11c → 11d → 11e → 11f, then 11g, 11h, 11i and 11j in any order, then 11k → 11l, with 11m running alongside from 11d onward. 11f is safety-critical and deliberately lands before the IDE features.
