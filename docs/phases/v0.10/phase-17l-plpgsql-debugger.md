# Phase 17l: Recording PL/pgSQL runs

| | |
|---|---|
| **Milestone** | v0.10.0 (moved from v0.9, not started there) |
| **Parent** | [Phase 17](../v0.9/phase-17-workspace.md) §17.9 |
| **Depends on** | Phase 14j (routine editor), 15e (PL/pgSQL parsing) |
| **Unblocks** | — |
| **Size** | L |

**Design:** [Recording a PL/pgSQL run](../../superpowers/specs/2026-12-27-routine-recording-design.md) · **Plan:** [build plan](../../superpowers/plans/2026-12-27-routine-recording.md) · **Decision:** [ADR-106](../../decisions/ADR-106-recorded-runs.md)

## Goal

Record one run of a PL/pgSQL function, procedure or trigger function on PostgreSQL, then step through it forwards and backwards with breakpoints, variables and the call stack (DBG-1). Nothing is installed on the server, and nothing the run does to the database stays. This replaces the debugger on the `pldbgapi` extension that was planned here; spike S25 is not needed.

## Work

- [x] **The recorded copy:** the steps of a body and the variables in reach at each; a report in front of every statement, on its own line. A body that is not understood is not recorded, with the reason.
- [x] **The recording:** steps, calls, values, messages and the end of the run; into, over, out, back and breakpoints; limits.
- [x] **The routines a run reaches,** by name and by trigger, and which of them the user may replace.
- [x] **The run** on a connection of its own that can only roll back; cancel, limits and a lost connection keep what was recorded.
- [x] **Start dialog:** the statement and its values, the routines to record, what is not undone; read-only refused, production and guard rules asked.
- [x] **Recording tab:** the source with the current line and breakpoints, stepping by button and key, variables, call stack, messages, result, record again.

## Tests

- Property: taking the reports out of the copy gives the original text; *Into* then *Back* returns to the same step.
- Integration on PostgreSQL 14 to 18: nested calls, triggers, handlers, records and quoted names; the function, the data and the sessions after success, error, cancel, limit and a killed connection.
- UI: the dialog, stepping, breakpoints, the stack, a changed value, the error's line, read-only and production connections.

## Acceptance

A breakpoint in a PL/pgSQL function stops the replay; stepping, variables and the stack match what the function did; afterwards the function and the data are as before, and no session is left on the server.

## Docs

`docs/user/routines.md`: "Record a run".

## Checked at the v0.10 freeze (2026-12-27)

Property tests: `without_its_reports_the_copy_is_the_original`, `stepping_keeps_its_rules`. Server: `saveslot-conformance/tests/record.rs`. UI: `saveslot-app/src/record_ui_tests.rs`. Acceptance met on PostgreSQL 15 and 18; 14, 16, 17 and 19 wait for the weekly run of 18.3.
