# Recent actions panel: redesign

Status: proposed. Builds on ADR-080 (action timings).

## Why

The status bar's "Recent actions" panel (`op_log.rs`) is hard to read:

- **Times are clipped.** The rows' fixed column widths add up to more than the panel's 560 px, so the right-hand time column is cut off.
- **Steps don't say what they did.** Steps show the operation kind and the first SQL keyword, so opening a table reads as five rows of "Query SELECT".
- **Nothing shows where the time went.** A 5.6 s schema load looks like any 60 ms query.

The owner wants the panel to look good and be easy to understand at a glance. They want a light, generic video-game touch, taken from speedrun timers: an action is a run, its steps are splits, and bars show each split's share. It stays in the app's own font and colours and applies to this panel only.

## Goals

- Every time is visible, at any window width the app supports.
- Each step of the common actions has a plain name (*Read columns*, *Estimate rows*, *Rows 1–500*).
- A bar per step, scaled to the action's total, shows where the time went at a glance.
- The slowest step of an action is marked, and slow or failed steps stay amber or red as today.

## Non-goals

- No pixel fonts, retro borders or game theme anywhere else.
- No change to what is timed or grouped (ADR-080 stands).
- No fix here for the table being described twice on open. That is a separate speed fix, offered afterwards.

## Anti-goals

- Game words that make the panel harder to read. UI copy stays plain (CLAUDE.md §4). The game feel comes from the layout (a timer-style total, splits with bars, a gold "slowest" mark), not from jargon.

## Approaches considered

The panel itself has one sensible build: it stays a GPUI popover. Where step names come from was the choice:

- **A. Name the step where the app runs it (chosen).** A `SessionHandle::step(name)` clone puts a display name on the record, alongside `labelled`, `background` and `in_action`. An unnamed step falls back to today's text. It touches about a dozen call sites.
- **B. More `OpKind` variants via `labelled`.** Rejected: the kind list would grow with every feature, and it would muddle the kinds' role as categories.
- **C. Bars only, no names.** Rejected: the steps stay unreadable.

## Design

### Data (`saveslot-core::timing`, `saveslot-pg`)

- `OpRecord` gains `step: Option<Arc<str>>`, the step's display name. It is set from a new `Timing` field.
- `SessionHandle::step(&self, name: impl Into<Arc<str>>) -> Self` returns a clone whose operations carry that name. Like the other clones, it is used for one piece of work and not stored.
- A pure helper in `saveslot-core::timing` lays an entry out for display. For each step it gives the bar's share of the action's total (0.0–1.0) and whether this is the slowest step. Only an action with two or more steps gets a slowest mark. It is unit-tested.

### Steps that get names (localised `step-*` keys)

| Action | Steps |
|---|---|
| Open a table | Connect, Read columns, Read enum labels, Describe table, Estimate rows, Describe for structure view, Read DDL (where it is a separate call), Rows *a*–*b* |
| Scroll, sort, filter, refresh | Rows *a*–*b* |
| Apply changes | Apply changes, Rows *a*–*b* (re-read) |
| Connect | Connect, List databases, Load objects |
| Run statements | Statement *n* of *m* (with its keyword as the target), Check editable |
| Apply changes to results | Apply changes, Re-run, Check editable |

Anything else keeps its kind label, so the rest of the app still works, just without a friendly name.

### Layout (`op_log.rs`)

```
 Recent actions                                            Clear
 ─────────────────────────────────────────────────────────────────
 ▾ Open public.Approval                                    13.1 s
   S7FI-PROD · 17:03:46 · 11 steps
     Connect                ▏                               0.4 s
     Read columns           ▍                               0.7 s
     Describe table         ████████████▌  ★ slowest        5.6 s
     Describe for structure ████████████                    5.4 s
     Estimate rows          ▏                               0.1 s
     Rows 1–500             ▍                               0.2 s
 ▸ Connect S7FI-PROD                                        3.9 s
   S7FI-PROD · 17:03:20 · 3 steps
   Ping · S7FI-PROD · 17:03:16                              22 ms   (grey)
```

- **Width:** 560 px, but never more than the window allows. Every row is a flex row with a fixed-width, right-aligned time column (tabular figures). The name column takes the rest and ends in an ellipsis. Nothing is clipped.
- **Action row:** a chevron, the action name in medium weight, and the total in a larger monospace figure, like a run timer. Below it, a muted line shows the connection, the clock time and the step count.
- **Split row:** indented. It shows the step name (or kind), the target muted when there is one, a bar up to about 160 px scaled to the action's total, and the time. The slowest step's bar and its "★ slowest" tag are gold (the theme's warning colour when the step is also slow, otherwise the accent colour). A failed step's bar and time are red, with ✕. A step of a second or more has an amber time, as today.
- **Single operations:** one line without a chevron, in grey when it is background work.
- **"and N more steps"** stays as the last split row.
- **Interaction:** unchanged. The newest action is open, a click toggles any action, and **Clear** empties the list.

## Tests

- **Core:** the layout helper's shares add up to the total and pick the slowest step; a single step gets no mark; a zero total is safe.
- **Driver:** `step()` names the records of a clone, and the original stays unnamed.
- **App:** opening a table gives an entry whose steps include *Read columns*, *Describe table* and *Rows 1–500*. Unit tests cover the new status and row text.
- The look itself is only verified in a real window by the owner. Tests cover the wiring, not the visuals.

## Left to the builder

The exact bar width, gaps and colours within the theme. Whether "Read DDL" is its own step depends on how the structure view's describe is called today.

## Docs

`docs/user/interface.md` (the panel's description), CHANGELOG (Changed, Internal), and an ADR-080 note that steps may carry a display name.
