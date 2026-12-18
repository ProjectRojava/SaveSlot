# Action timings: one total per user action

Follows `2026-12-17-operation-timings-design.md` (ADR-079). New ADR: ADR-080.

## Intent

The status bar shows how long the last database operation took. One click usually sets off
several operations. Opening a table, for example, runs a connect, a column read, enum lookups, a
describe, a row estimate and page fetches. The item shows only the last of these (the page fetch),
which understates the wait. The owner wants the item to show the **sum of every step the last
action set off**, and clicking it to **split that total into its steps**. This applies to every
action that talks to the database, not just opening tables.

## Goals

- Every user action that touches the database is one *action* with a name, for example
  `Open public.orders`, `Scroll public.orders` or `Apply changes`.
- The status bar item shows `<action name> · <total>`, where the total is the sum of the action's
  step times. The total grows live while steps are still arriving.
- The popover lists recent actions, newest first. The newest action is expanded to show its steps
  (kind, target, time); any other action expands on click.
- Each step is timed from when the database starts working on it, not from when it was queued, so
  that queued steps (pages requested together) are not counted twice.
- Scrolling: page loads that follow each other with less than 0.5 s between them form one
  `Scroll` action.

## Non-goals and anti-goals

- No persistence (unchanged from ADR-079: in memory, 200 entries).
- Work nobody started just now never takes over the status item: auto-refresh timers, pings,
  schema re-checks, and the editor's completion and hover lookups. These stay logged as single
  background entries.
- No values in records, unchanged.
- It must not cost a redraw per step (the inbox and bell stay as they are).

## Approaches considered

1. **Explicit action tags (chosen).** The app creates an `ActionTag` at each gesture and runs the
   gesture's work on `session.in_action(&tag)`. Records carry the tag, and the log groups by it.
   This is exact, works across sessions (open table uses a fresh connection plus the profile's
   main session), and lets places that are not marked degrade to single-step entries.
2. **Group by time window.** Steps within N ms of each other are merged. This needs no call-site
   changes, but it merges unrelated work (an auto-refresh landing during a click) and splits slow
   actions. Rejected.
3. **Ambient context (task-local action).** GPUI futures are executor-agnostic and the driver
   runs on tokio, so there is no shared task-local. Rejected.

## Design

- **Core (`saveslot-core::timing`).**
  - `ActionTag { id, name }`, with ids from a process-wide counter.
  - `OpRecord` gains `action: Option<ActionTag>`.
  - `OpLog` keeps entries, not records. An entry is either an action (steps grouped by tag id) or
    a single unmarked record.
  - Entries are ordered by id (an action's id is taken when the user acts, and a single record's
    id when it arrives).
  - Each entry holds at most 100 steps; further steps are counted into the total and shown as
    "and N more".
  - The total is the sum of the steps. The entry is ok when every step is.
  - The latest foreground entry is the newest action, or the newest single record not marked
    background.
- **Driver (`saveslot-pg`).**
  - `SessionHandle::in_action(&ActionTag)` returns a clone whose records carry the tag.
  - `connect_in(rt, profile, password, Option<&ActionTag>)` times the connect inside an action.
  - Every command carries a start mark (`Arc<OnceLock<Instant>>`), which the actor (PostgreSQL,
    fake or SQLite thread) sets when it dequeues the command.
  - A step's time runs from that mark to its answer, or from the call when the command never
    started.
  - Multi-command operations timed as one (`as_one`) share the mark of their untimed clone, so
    they run from their first command's start.
- **App.**
  - The status item and the popover show entries.
  - Every place in the catalog below creates a tag at the gesture and uses tagged sessions for its
    work.
  - The paged grid holds a current action. Open, sort, filter and refresh each set a new one.
    Scrolling reuses the current action while fetches are in flight or the last one finished
    under 0.5 s ago; otherwise it starts a new `Scroll` action.
  - Prefetch pages belong to the action that caused them, so the `background` flag on page
    fetches goes.

## Catalog of actions to mark

- **Table tab:**
  - Open a table, or follow a foreign key.
  - Scroll.
  - Sort, filter and refresh.
  - Quick-filter values.
  - Full cell value.
  - Add or delete a column.
- **Changes:**
  - Apply changes.
  - Bulk edit.
  - Save edits made in query results.
- **Query tab:**
  - Run a statement or a script.
  - Explain.
  - Routine compile.
- **Connections:**
  - Connect a profile (connect plus model load).
  - Refresh or expand the object tree.
  - Find usages.
- **Dialogs:**
  - Create, alter, drop or rename an object.
  - Grants.
  - Maintenance.
  - CockroachDB jobs.
  - Copy table.
  - Test data.
- **Tabs:** diagram, admin (manual refresh), schema compare, generate, search data.
- **Long jobs:** export, import, dump.

## Left to the builder

- Action names and their wording, in the locale file.
- How each call site threads the tag through.
- The exact popover layout, within the existing 520 px panel.
