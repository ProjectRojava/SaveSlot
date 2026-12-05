# ADR-016: Folders, background tasks, shared sessions, Settings window, localization groundwork

- **Status:** Accepted. Part of Phase 9; adds to ADR-012. SSH tunnels, cloud IAM tokens and the dockable shell are still not done.

## Data source folders (9.4)
- A profile has an optional `folder` path (`Prod/EU`, at most 8 levels, names up to 64 characters, no control characters). Folders live in `connections.toml` as `[[folders]]` (`path`, optional `color`), so an empty folder survives a restart. Old files load unchanged.
- Colour is inherited: a profile without its own colour takes the nearest ancestor folder's colour. It is resolved **when connecting** (the profile's `color` is set to the effective one) so every existing use (production confirmations, the window tint) follows without changes.
- All path logic (normalize, move, rename, delete, row order, colour) is pure and unit tested in `saveslot-core::folders`. Deleting a folder moves its contents up one level; nothing is deleted. Moving a folder into itself or onto an existing path is refused.
- Not done: drag and drop (Rename/Move use the form field and the context menu), folders in the schema explorer.

## Background tasks (9.6)
- `saveslot-core::tasks::TaskBoard` is the pure model: Queued → Running → Done/Failed/Cancelled, progress, rate, ETA, per-kind concurrency (`next_to_start`), last 50 finished kept.
- `saveslot-app::TaskManager` is a global entity around the board plus a cancel hook and the result path per task. Features register their work and report to it; the status bar, the Background Tasks window and the quit dialog only read it.
- The export keeps its streaming code and registers itself. At most 2 exports run; further ones wait as *Queued* and start by themselves when a slot frees (previously a third export was refused). A bad destination still fails immediately; for a queued export it fails when its turn comes.
- Quitting with active tasks lists them and offers *Cancel all and quit* / *Keep running*. Cancelling a task of a feature that does not finish quickly is the feature's job.
- Not done: tasks reserving sessions from a per-profile pool (the export still opens its own session), a "Show log" per task, history/task-log persistence.

## Services window and shared sessions (9.5)
- The Services window lists the metadata sessions (per database) and the console/data sessions with their state: *Idle*, *Busy*, *In transaction*, *Transaction failed*, *Broken*. It refreshes twice a second while open. Actions: Cancel (re-sent until idle, ADR-008), Reconnect (when the connection is lost), Attach/Detach for the active console.
- A console can run on another console's session. The attachment is a map `tab → owner tab` in `ProfileConnections`; the transaction state is read from the session itself, so a console whose peer opened a transaction does not send a second `BEGIN`. Consoles on a shared session show "Shared session" with a link icon. Attaching is refused while the console runs a statement or has its own open transaction. It takes the owner's database.
- When the owner closes, the first attached console inherits the live session (and its transaction); a session is closed only when no console uses it. Closing a tab that shares a session never rolls back the others' transaction.
- Not done: Close for a single session from the Services window, savepoint state across consoles (each console tracks its own list).

## Settings (9.9)
- The window has a category list, a search box (label and key), a *Modified only* filter and *Reset* per setting. `UserSettings::flat`, `modified_keys` and `reset_key` work on the serialized form, so a new key is covered automatically.
- Saving edits the existing file with `toml_edit`: comments, order and formatting stay; only changed values are rewritten. A missing or unparseable file is written fresh (an unreadable one is still moved aside on load).
- New `[editor]` section: `font_family`, `font_size`, `line_height_percent`, `ligatures`. They are applied to the editor element at render time (size scales with the interface size). Ligatures are switched off by disabling `calt`.
- Every key is reachable from the window; key bindings stay in the file.
- Not done: per-console overrides of the row limit, fetch size and timeout (only the global defaults exist).

## Localization groundwork (9.10)
- `i18n.rs` loads `locales/en-US.ftl` (Fluent) and offers `t!("key", name = value)`. A missing key shows the key and logs a warning. A unit test checks that every `t!` key exists and every message is used.
- Only the Phase 9 windows (Background tasks, Services, the new Settings chrome) use it. The rest of the application's strings, and the lint against literals in render paths, are **not** migrated yet.

## Consequences
- New dependencies: `toml_edit`, `fluent-bundle`, `unic-langid` (all permissive licences).
- `ExportStatus` gained `Queued`; code that matched on it must handle the waiting state.
