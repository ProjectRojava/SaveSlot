# Phase 14l: Virtual foreign keys and columns

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.6 |
| **Depends on** | Phases 11 and 12 |
| **Unblocks** | 14m (virtual edges) |
| **Size** | M |

## Goal

Relationships and computed columns that exist only in SaveSlot (SC-6).

## Work

- [ ] Declare a virtual FK in the explorer (from column → to table/column) or from a quick action on a join the analysis sees often; stored in workspace `.saveslot/virtual.toml` (user-level file until Phase 17 adds workspaces).
- [ ] Virtual columns: an expression evaluated in the grid query as an extra column (`expr AS name`), read-only.
- [ ] Consumers: FK navigation (Phase 12), join completion (Phase 11), diagrams, dependencies view; virtual items are visually distinct everywhere.

## Tests

- Unit: `virtual.toml` round trip; stale references are reported, not fatal.
- UI: FK navigation and join completion through a virtual key.

## Acceptance

A virtual FK makes FK navigation and join completion work on a schema without real FKs.
