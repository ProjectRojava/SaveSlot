# Phase 4: SQL Editor and Query Execution

| | |
|---|---|
| **Depends on** | Phase 2 (sessions, tabs). Reuses the Phase 3 `ResultSetDelegate` for results. If Phase 3 isn't merged yet, use a minimal `DataTable` delegate and swap it later |
| **Unblocks** | Phase 7 |
| **Can run in parallel with** | Phase 3, Phase 5 |
| **Size** | M (GPUI Kit's `Editor` provides highlighting, line numbers, search, and decorations) |
| **Design refs** | [§6.4 Session topology](../../design.md#64-session-topology), [§8 SQL execution](../../design.md#8-sql-execution) |

## Goal

The user can open query tabs, write SQL with syntax highlighting, run the statement under the cursor, a selection, or the whole script, see one result per statement, cancel long queries, read errors pointing at the exact location, manage transactions explicitly, and find past queries in history.

## In scope

- SQL lexer and statement splitter in `saveslot-core::sql`
- `run_script` in the driver with a bounded row fetch, notices, and command tags
- Query tab: editor + results split, result tabs, messages tab
- Cancel, elapsed timer, and transaction state badge
- Error mapping to editor position
- Query history (store + panel)
- DDL detection → schema cache invalidation

## Out of scope

- Schema-aware autocomplete (post-0.1; GPUI Kit's `Editor` has completion-provider hooks to build on. Keyword completion is optional, only if trivial)
- Saving or opening `.sql` files is **stretch**: include it if it fits, otherwise post-0.1
- `EXPLAIN` visualizer (plain text results only)
- Query parameters / variables

## Work breakdown

### 4.1 Lexer and splitter (`saveslot-core::sql`)

- [ ] Tokenizer handling: whitespace, `--` comments, nested `/* */` comments, `'…'` with `''` escape, `E'…'` with backslash escapes, `U&'…'`, `"ident"` with `""`, `$tag$…$tag$` (including `$$`), numbers, operators, `;`, and `::`.
- [ ] `split(sql) -> Vec<StatementSpan { byte_range, first_keyword }>` ignoring empty statements and comment-only chunks.
- [ ] `statement_at(sql, cursor_byte) -> Option<StatementSpan>`: if the cursor is right after a `;`, pick the preceding statement.
- [ ] `byte_offset → (line, col)` mapping, respecting UTF-8 char columns (server `position` is 1-based **characters**).
- [ ] Fuzz test with `proptest`: splitting then joining preserves the input, and the lexer never panics on arbitrary input.
- [ ] Unit tests with tricky fixtures: functions with `$$` bodies containing `;`, `DO` blocks, `COPY … FROM stdin` (flagged unsupported), and CRDB-specific syntax (`SHOW RANGES`, `AS OF SYSTEM TIME`, `UPSERT`).

### 4.2 Driver: `run_script`

- [ ] `RunOptions { max_rows, stop_on_error, statement_timeout: Option<Duration> }`.
- [ ] Execute statements **one by one** on the tab's query session, so the UI can show per-statement progress and results.
- [ ] For each statement, return `StatementOutcome::{ Rows(ResultSet), Command { tag, rows_affected }, Error(DbError) }` + elapsed time.
- [ ] Bounded fetch per the Phase 0 S3 / ADR-003 outcome. Set `truncated = true` and offer "Fetch all" (re-runs with `max_rows = None` after a confirmation if the estimate is huge) and "Export…" (Phase 7).
- [ ] Capture notices (`NoticeResponse`) into the outcome with severity.
- [ ] Track transaction status after each statement (from ReadyForQuery status: idle / in-transaction / failed-transaction) and expose it as `SessionState`.
- [ ] Unsupported in v0.1: `COPY … FROM STDIN` / `TO STDOUT` from the editor and `LISTEN` → clear error message.

### 4.3 Query tab UI

- [ ] New query tab via the `NewQueryTab` action (`Ctrl+T`), a toolbar button, or the sidebar "SELECT * …" item, which opens prefilled with `SELECT * FROM "schema"."table" LIMIT 100;`.
- [ ] `QueryTab` entity bound to (profile, database), shown in the tab header. A database `Select` in the tab rebinds it, which closes the tab's session after confirmation if a transaction is open.
- [ ] Lazily opens its **own query session** on the first run (design §6.4).
- [ ] Layout: `v_resizable` with the editor (top) and results (bottom). The split size is persisted (`ResizablePanelEvent::Resized`).
- [ ] Editor: GPUI Kit `Editor` with `EditorState::new(window, cx).language("sql").line_number(true)` (the `tree-sitter-sql` feature), built-in search, and a monospace font + size from settings.
- [ ] Current-statement highlight: after each edit or cursor move, compute `statement_at(cursor)` with SaveSlot's lexer (debounced, ~50 ms) and set a subtle line/range decoration via the editor's decoration API.
- [ ] Actions in the `SqlEditor` key context: `RunStatement` (`Ctrl+Enter`), `RunAll` (`Ctrl+Shift+Enter`), `CancelQuery` (`Esc` while running), `Commit`, and `Rollback`. Toolbar buttons dispatch the same actions. The toolbar also has a max-rows `Select`, a "stop on error" `Checkbox`, and the transaction badge.
- [ ] Check that `Ctrl+Enter` / `Esc` don't collide with the editor's built-in bindings (newline, close search). Key-context precedence decides; adjust chords if needed.
- [ ] If text is selected, Run executes the selection (split into statements).

### 4.4 Results area

- [ ] One result tab per executed statement (GPUI Kit `Tabs`): `Result 1 (500 rows, truncated)`, `Result 2 (UPDATE 3)`, `Error`. Plus a persistent **Messages** tab (notices, command tags, timings, errors in a log-style list).
- [ ] Row results use `DataTable` with the Phase 3 `ResultSetDelegate` (read-only), with copy and the inspector.
- [ ] Command results: a tag, rows affected, and elapsed time.
- [ ] Errors: a full `DbError` panel (code, message, detail, hint, where, position) + "Copy error" + "Go to position", which moves the editor cursor and adds an error decoration (red underline / gutter marker) on the token.
- [ ] Running state: a per-statement `Spinner`, an elapsed counter, and "Statement 3 of 7". The counter is a `cx.spawn` loop that awaits a 100 ms background-executor timer and calls `cx.notify()`, stored as a `Task` that is dropped when the run ends.

### 4.5 Cancel and transactions

- [ ] Cancel = `SessionHandle::cancel()` (pgwire cancel → CRDB `CANCEL QUERY` fallback). The UI shows "Cancelling…" until the statement returns `57014 query_canceled`.
- [ ] Remaining statements in a script are skipped after a cancel.
- [ ] Transaction badge states: none / `In transaction` (amber) / `Transaction failed, roll back required` (red).
- [ ] Closing a tab, switching DB, or disconnecting with an open transaction → an `AlertDialog` "Commit / Rollback / Cancel". Default focus is Rollback.
- [ ] CRDB `40001` inside a *user* transaction is shown as a normal error with a hint ("CockroachDB asks you to retry the transaction"). There is no automatic retry.

### 4.6 History

- [ ] `saveslot-store::history`: append-only JSONL with fields `{ts, profile_id, database, sql, duration_ms, outcome, rows, truncated}`, rotated at 10k entries (configurable).
- [ ] Never record result data. Edit-plan SQL (Phase 6) is recorded with placeholders only.
- [ ] History side panel in query tabs (right `h_resizable` panel, toggled by a `ToggleHistory` action): a search `Input`, a virtualized list (`v_virtual_list` or GPUI Kit `List`) of time, DB, first line, and status icon. Click to insert at the cursor, double-click to open in a new tab.
- [ ] Per-profile filter toggle.

### 4.7 DDL detection

- [ ] If a successful statement's first keyword is in {CREATE, ALTER, DROP, COMMENT, GRANT, REVOKE, TRUNCATE, RENAME…} → the `QueryTab` emits a `DdlExecuted { profile, database }` event → the Phase 2 cache marks that database stale, and the tree shows a subtle "↻ refresh" hint (no auto-reload, to avoid jank).

## Acceptance criteria

1. With the cursor in the 2nd of three statements, `Ctrl+Enter` runs only that one. `Ctrl+Shift+Enter` runs all three and produces three result tabs.
2. A script with a `$$`-quoted function body containing semicolons is split correctly, and the function is created.
3. A syntax error on line 12 moves the cursor to line 12 at the exact column when you click "Go to position" (including lines with multi-byte characters before the error).
4. `SELECT generate_series(1, 10_000_000)` returns 1,000 rows marked truncated quickly, without client memory spikes (PG and CRDB).
5. `SELECT pg_sleep(60)` (PG) and an equivalent long query on CRDB can be cancelled within ~1 s, and the UI stays responsive throughout.
6. `BEGIN; UPDATE …;` shows the "In transaction" badge. Closing the tab prompts, and Rollback really rolls back (verified from another tab).
7. `RAISE NOTICE` in a `DO` block appears in Messages.
8. History persists across restarts and is searchable. Running `CREATE TABLE` in an editor flags the tree as stale.
9. A read-only profile: `INSERT` fails with the server's read-only error, shown cleanly.

## Testing

- Unit + proptest: lexer and splitter, position mapping, DDL keyword detection.
- Integration: `run_script` on both DBs covering rows, commands, errors with position, notices, truncation, cancel, transaction status transitions, and statement timeout.
- UI (GPUI test harness): `QueryTab` with a fake session. Dispatch `RunStatement` / `RunAll` / `CancelQuery` and check result tabs, the stale result dropped after a re-run, the cancel flow, and the close-with-transaction dialog.

## Risks

- **SQL grammar quality:** `tree-sitter-sql` may mis-highlight some Postgres/CockroachDB syntax (`$$` bodies, `E''` strings, CRDB-only statements). This is cosmetic only; execution uses SaveSlot's own splitter. Accept for beta, or contribute grammar fixes.
- **Editor decoration API** (setting range highlights and moving the cursor programmatically) may differ from what Phase 0 spike S8 assumed. Fallback: a gutter marker only, plus a "line N, column M" label on the error panel.
- **Keybinding conflicts** with the editor's built-in actions: resolved by key-context precedence. Covered by the keymap conflict test in Phase 7.
- **Bounded fetch** depends on ADR-003. If it's cursor-based, `DECLARE` only works for SELECT-like statements, so other row-returning statements (`INSERT … RETURNING`, `SHOW`) fall back to a full fetch with a hard client cap + cancel.

## Definition of done

The acceptance criteria pass on both DBs, the splitter has fuzz tests in CI, and the history format is documented in `docs/user/query-history.md`.
