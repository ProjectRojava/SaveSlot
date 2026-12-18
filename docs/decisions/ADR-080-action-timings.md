# ADR-080: Action timings

Status: accepted. Amends ADR-079 §2 and §6.

## Context

ADR-079 times every database operation, and the status bar shows the newest one. One click usually sets off several operations. Opening a table, for example, does all of the following:

- connects the tab's session;
- reads the columns and enum labels;
- describes the table twice (once for the grid and once for the structure view, with its DDL);
- estimates the rows;
- fetches pages.

The status bar showed only the last of these steps, which understated the wait. The owner asked for the item to show the sum for the whole action, and for a click on it to split that sum into its steps, for every action that touches the database.

## Decisions

1. **Explicit action tags.** The app creates a `saveslot_core::timing::ActionTag` (a process-wide id and a display name such as `Open public.orders`) where the user acts. The action's work runs on `SessionHandle::in_action(&tag)` clones. A connect the action needs goes through `SessionHandle::connect_in(…, Some(&tag))`, or through `ProfileConnections::session_in` for metadata sessions. Each record carries its tag.
   - Grouping records that arrive close together in time was rejected. It merges unrelated work, such as an auto-refresh landing during a click, and it splits slow actions.
   - An ambient, task-local action was rejected. GPUI futures and the tokio runtime share no task-locals.
2. **The log groups by tag.** `OpLog` now keeps *entries*. An entry is either an action, with its steps and their summed total, or a single operation that has no tag.
   - Entries are ordered by id. An action's id is taken when the user acts, so steps that arrive late join their action where it stands. A step whose action has already been evicted is dropped with it.
   - An action keeps its first 100 steps and counts the rest.
   - Past 200 entries, the oldest background entry is evicted first, and only then the oldest entry. A steady auto-refresh therefore cannot push out a long import before its last step arrives.
   - Actions are never background work. A single background operation is never the item that the status bar shows.
3. **Steps are timed from the start of their work (amends ADR-079 §2).**
   - Each command reaches its actor in an `Envelope` that carries a start mark (`Arc<OnceLock<Instant>>`). The PostgreSQL actor, the fake actor and the SQLite thread set the mark when they take the command off the queue.
   - A step's time runs from that mark to its answer, or from the call when the command never ran.
   - Operations timed as one (`as_one`) share the mark of their `untimed` clone, so they are timed from their first command's start.
   - Without the mark, pages requested together would each include the others' work, and the action's sum would overstate the wait.
4. **Who starts an action.**
   - **Profile connect:** the connect is an action. The workspace adopts the connect's tag before the sidebar starts, so the first database list and the first object load are steps of the connect.
   - **Opening a table:** this is one action shared by the data tab and the structure view.
   - **The paged grid's current action:**
     - Open, sort, filter and refresh each set a new action.
     - Pages fetched while that action's fetches are in flight, or less than 0.5 s after its last one landed, belong to it.
     - Any other fetch starts a `Scroll` action.
     - Prefetched pages therefore belong to the action that caused them, so they are no longer background work (amends ADR-079 §6).
   - **Applying changes:** this includes the re-read that follows (`refresh_in`).
   - **A console run:** this includes its connect and the editability checks that follow it.
   - **Everything else:** dialogs, tabs, exports, imports and dumps each create a tag where they start their work.
5. **Untagged work stays visible.** An operation with no tag is a single entry, as before. Background work stays background: latency pings, the timed schema re-check and the administration auto-refresh. A feature that forgets to tag its work therefore shows its steps one by one, rather than hiding them.

6. **Steps can be named.** `SessionHandle::step(name)` returns a clone whose records carry a display name (`OpRecord.step`), such as *Read columns* or *Rows 1–500*. A step without a name reads as its kind. The panel draws each step's share of its action's total as a bar (`saveslot_core::timing::splits`) and marks the slowest step of an action that has two or more.

## Consequences

- A new feature that talks to the database creates an `ActionTag` where the user acts and uses tagged sessions, or its steps show up as separate entries.
- A tagged clone must not be stored for later, unrelated work. Long-lived sessions (data tabs, consoles, the administration tab) keep the untagged handle and tag a clone for each action.
- `Command` sends go through `SessionHandle::send`, which wraps them in an envelope. The envelope's fields are private, and an actor reaches the command only through `Envelope::open`, which sets the start mark. A new engine's actor therefore cannot skip it.
- Nothing in the status bar or the panel depends on the engine. In-process engine work is recorded as `OpKind::EngineCall`, and `saveslot-conformance/tests/timing.rs` runs every engine through the timing contract (an action's steps, step names, timing from start). A new engine joins the suite and must pass it.
