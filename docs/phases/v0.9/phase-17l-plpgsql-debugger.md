# Phase 17l: PL/pgSQL debugger (stretch)

| | |
|---|---|
| **Parent** | [Phase 17](phase-17-workspace.md) §17.9 |
| **Depends on** | 17a (S25 go); Phase 14j (routine editor), 15e (PL/pgSQL parsing) |
| **Unblocks** | — |
| **Size** | L |

## Goal

Step through a PL/pgSQL function in the routine editor: breakpoints, stepping, variables and the call stack, on PostgreSQL servers with the `pldbgapi` extension (DBG-1). Only if S25 is go; if it is no-go or not finished at feature freeze, it moves to a later milestone without blocking v0.10.

## Work

- [ ] **Detection** of `pldbgapi` (a capability set from the server, not the engine); when missing, the routine editor explains how to install it and that managed services may not offer it. SaveSlot never creates the extension.
- [ ] **Debug sessions** on dedicated connections (target and proxy), never a console's session; cleaned up on stop, disconnect, window close and crash of the target. A debug run is refused on read-only profiles when the routine writes, and confirmed on production profiles.
- [ ] **UI:** breakpoints in the routine editor gutter; start with parameter values (the existing parameter dialog); step over, into, out, continue, stop; variables panel (edit where the extension allows it); call stack; the current line highlighted, mapped through 15e's body offsets.
- [ ] **Cancel** through `cancel_until_idle`; a stopped debug run leaves no session behind.

## Tests

- Integration on a PostgreSQL test server with `pldbgapi` (a new container image or the seeded one extended): breakpoint hit, step into a nested call, variable values, stop cleans up both sessions.
- UI: gutter breakpoints, stepping controls, stack navigation.

## Acceptance

A breakpoint in a PL/pgSQL function stops the run; stepping, variables and the stack match the function's state; stopping leaves no session on the server.

## Docs

`docs/user/routines.md`: debugging, the extension, its limits.
