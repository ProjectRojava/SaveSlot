# ADR-008: SQL editor and statement execution (Phase 4)

- **Status:** Accepted. Amends ADR-003 (bounded fetch).

## Decisions

- **Bounded fetch = `SELECT * FROM (<stmt>\n) AS t LIMIT n+1`, not a cursor.** ADR-003 chose `DECLARE … CURSOR` + `FETCH`. Building the editor showed
  CockroachDB evaluates a cursor's query *eagerly inside `DECLARE`* (`SELECT pg_sleep(15)` blocks `DECLARE` itself) **and ignores wire cancels for it**;
  the `CANCEL QUERIES` fallback does not reach the cursor's internal statement either. The subselect form stops the server after n+1 rows
  (`generate_series(1, 10000000)` returns 1,000 rows in well under a second on both servers), is an ordinary statement (wire cancel works, no `BEGIN`/savepoint
  wrapper, transaction state untouched) and gets types from a `prepare`. A newline precedes the closing `)` so a trailing `-- comment` cannot swallow it.
  If the wrapper is the problem (data-modifying `WITH`, duplicate column names, an error position inside the wrapper) the statement is run as written, so
  the user sees its real result or error. `WITH … INSERT … RETURNING` therefore runs exactly once. Error positions are mapped back by the wrapper's length.
- **Only `SELECT`/`WITH`/`VALUES`/`TABLE` are wrapped.** `SHOW`, `EXPLAIN`, DML with `RETURNING`, … run plainly with a client-side row cap (the server still produces
  all rows). "Fetch all" (`max_rows = None`) buffers everything: use with care.
- **Transaction status** is probed after plain statements: CockroachDB `SHOW TRANSACTION STATUS` (`NoTxn`/`Open`/`Aborted`); PostgreSQL
  `now() <> statement_timestamp()` (true only after an earlier statement of the same transaction) with `25P02` meaning *failed*. The protocol's ReadyForQuery status is
  not exposed by `tokio-postgres`.
- **Cancel:** a wire cancel only reaches a statement that is already executing, so the UI re-sends it every 400 ms until the session is idle (`cancel_until_idle`).
  On cancel the rest of a script is skipped. A statement timeout (`ExecOptions`) fires the same cancel server-side. CockroachDB may end `pg_sleep` early instead of
  raising `57014`; the tab labels the result "Cancelled" whenever a cancel was requested.
- **Positions:** the server's position is a 1-based **character** offset into the statement sent. PostgreSQL reports it for syntax errors; CockroachDB does not, so it
  is recovered from the `DETAIL` caret line (a *byte* column, listing the statement up to the failing line).
- **Notices** are collected by polling `Connection::poll_message` instead of awaiting the connection, and delivered with the next statement result.
- **Lexer/splitter** (`saveslot-core::sql`): comments (nested), `'…'`, `E'…'`, `U&'…'`, `"…"`, `$tag$…$tag$`, `$n`, numbers; SQL-standard
  `BEGIN ATOMIC … END` function bodies; `COPY … STDIN/STDOUT` and `LISTEN` are refused with a clear message. Property tests (proptest, in `cargo test`) cover: never
  panics, tokens partition the input, spans + gaps reassemble the input, positions round-trip.
- **Editor features** use GPUI Kit's `Editor`: `LineDecorationProvider` for the current-statement band, `DiagnosticSet` for the error underline, `set_cursor_position`
  for "Go to position". `Ctrl+Enter` / `Ctrl+Shift+Enter` / `Esc` are bound in a `SqlEditor` key context; whether they beat the editor's own bindings in a real window
  is **unverified** (tests dispatch the actions directly).
- **Sessions:** a query tab opens its own session on first run (counted in the status bar, closed with the tab). Rebinding the database is refused while a
  transaction is open.
- **History:** `saveslot-store::history` (JSONL, rotation at 10k, torn-line safe); format in `docs/user/query-history.md`.
- **DDL detection:** first keyword in {CREATE, ALTER, DROP, COMMENT, GRANT, REVOKE, TRUNCATE, RENAME, …} after a *successful* statement emits `DdlExecuted`; the Phase 2 cache
  marks the database stale and the sidebar reloads the expanded stale nodes (it does not wait for F5, which is how Phase 2 already behaved).

## Not done / limits

- Result grids support copying and inspecting the selected **cell** only (no range copy yet), and sort client-side.
- The max-rows chooser is a cycling button (100 → 500 → 1,000 → 5,000 → 10,000), not a `Select`.
- Saving/opening `.sql` files (stretch) and autocomplete are not implemented.
- The close-with-transaction dialog is an alert dialog with *Rollback* (default) / *Cancel* and an extra *Commit and close* button. (ADR-108 makes *Cancel* the default and changes when the tab closes.)
- Nothing was looked at in a real window (no screenshot facility here).
