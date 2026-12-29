# ADR-011: Export, settings and the shortcut table (Phase 7)

- **Status:** Accepted.

## Streaming export

- **Transport.** `SessionHandle::stream(sql, batch_rows, snapshot)` runs the statement once through the extended protocol and sends batches over a bounded channel (2 batches), so a slow
  writer slows the read through TCP back-pressure (`tokio-postgres` bounds its per-request channel to one message). The statement is wrapped so every column arrives as text:
  `SELECT "c1"::text, … FROM (<stmt>\n) AS saveslot_t("c1", …)`. Renaming columns positionally means duplicate or empty column names cannot clash, and the values are the same text the grid shows (ADR-003).
  ADR-003's "DECLARE cursor + FETCH" is **not** used: CockroachDB cursors are eager and uncancellable (ADR-008).
- **Safety.** The export transaction is `BEGIN READ ONLY`, so an export can never write (a data-modifying `WITH`, `INSERT … RETURNING` are refused by the server on both PostgreSQL and CockroachDB; tested).
  `SET LOCAL statement_timeout = 0` keeps the user's interactive statement timeout from cutting a long export short.
- **CockroachDB snapshot.** Opt-in: `BEGIN READ ONLY AS OF SYSTEM TIME follower_read_timestamp()` (slightly stale, no retries under write load). It worked on the single-node dev cluster used for tests.
- **Cancel.** Dropping the receiver or `cancel` sends a wire cancel; the export session is single-purpose and closed afterwards (a half-read extended-protocol stream is not reusable, ADR-003 §3).
  Cancelling while the first row has not arrived works because the cancel makes the statement fail with 57014, which the runner reports as "cancelled".
- **Files.** Data goes to `<name>.partial` and is renamed on success; dropping the sink (cancel, error, quit) removes it, and an existing file is only replaced by a successful export (`ExportSink`).
- **Writers** (`saveslot-core::export`) are hand-written rather than using the `csv` crate: the options matrix (NULL vs. empty string, always-quote, CRLF, BOM) is small, and a property test round-trips arbitrary text through an RFC 4180 reader.
  With an *empty* NULL representation an empty string is written as `""` so the two stay distinguishable. JSON typing is opt-in; numbers that are not valid JSON numbers (`NaN`), invalid JSON in `json` columns, and everything else fall back to strings.
- **Limits.** A set-returning function in `FROM` (`select g from generate_series(…) g`) is materialised by PostgreSQL before the first row, so such an export shows no progress for a while; `select generate_series(…)` streams. Only 2 exports run at once (each holds a connection).
- **Known gap:** an export does not include unapplied grid edits; it reads the server's data.

## Settings

`settings.toml` (versioned, atomic writes, corrupt/newer files moved aside, unknown keys ignored, every value clamped by `UserSettings::sanitized`) lives in `saveslot-store`.
Session-level settings (time zone, statement timeout) travel as private keys in a *copy* of the profile's `options` (`saveslot.timezone`, `saveslot.statement_timeout_ms`) set at connect time, so they apply to connections opened afterwards and are never saved or sent as server options.
The time zone is validated twice (settings, driver) because it is interpolated into a `SET`. Changing the theme resets GPUI Kit's base font size, so `set_dark` re-applies the interface scale; the scale itself is the theme's `font_size` (the window root copies it to the rem size every frame).
Page size, row limit, session limit and history size apply to tabs and sessions opened after saving (not to already-open grids).

## Shortcut table

*Replaced by ADR-100.*

`keymap::DEFAULT_BINDINGS` is the single source of truth for registering keys, the F1 overlay and the audits (no two actions on one chord in one context; every chord parses; every action is bound or listed in `UNBOUND_ACTIONS` with a reason; overlapping chords across contexts are an explicit, reviewed list).
`[keybindings]` overrides in `settings.toml` are bound globally after the defaults; each chord is validated (`chord_problem`) because GPUI accepts any word as a key.

## Robustness fix found on the way

`DriverRuntime` could be dropped from one of its own worker threads (a detached future holding the last `Arc` finishing there), which panicked inside tokio and aborted the process (seen as a ~1-in-4 flake in the new cancel tests). `shutdown` now stops without waiting when called inside a runtime (regression test in `runtime.rs`).
