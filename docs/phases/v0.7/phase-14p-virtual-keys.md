# Phase 14p: Virtual foreign keys and columns

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.12 |
| **Depends on** | Phases 11 and 12 |
| **Unblocks** | 14r (virtual edges) |
| **Size** | M |

## Goal

Relationships and computed columns that exist only in SaveSlot (SC-6).

## Work

- [ ] **Declaring virtual foreign keys.** Declare one in the explorer (from a column to a table and column), or with a quick action on a join the analysis sees often.
- [ ] **Storage.** Virtual keys and columns are stored per data source in a user-level `virtual.toml` (`saveslot-store`); Phase 17 moves the file into the workspace (`.saveslot/virtual.toml`).
- [ ] **Virtual columns.**
  - An expression added to the grid query as an extra, read-only column (`expr AS name`), with the query built by `saveslot-core`.
  - The expression must parse as one expression, so nothing else can ride along with it.
- [ ] **Consumers:**
  - Foreign-key navigation, through `fk_nav::fk_links` (the hook ADR-040 left for this).
  - Join completion (Phase 11).
  - The dependencies view.
  - Diagrams (14r).
- [ ] Virtual items look different from real ones everywhere.
- [ ] References to missing tables or columns are reported, not fatal.

## Tests

- Unit: `virtual.toml` round trip; stale references reported; an expression that is not a single expression is refused.
- UI: foreign-key navigation and join completion through a virtual key.

## Acceptance

A virtual FK makes FK navigation and join completion work on a schema without real FKs.

## Docs

`docs/user/schema-tools.md`: virtual foreign keys and columns.
