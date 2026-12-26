# Phase 22g: Field fixes and release

| | |
|---|---|
| **Status** | Draft, for later (see the [parent](phase-22-real-servers.md)). Fill in 22g.1 at v0.11 feature freeze |
| **Parent** | [Phase 22](phase-22-real-servers.md) |
| **Depends on** | 22b to 22f |
| **Unblocks** | v0.13 |
| **Size** | M |

## Goal

Fix what people report about v0.11, and ship v0.12.0 without breaking anything earlier versions promised.

## Work

### 22g.1 Passed on from v0.11

- [ ] Filled in at v0.11 feature freeze. Known candidate: the language server, if Phase 21 moved it. It does not fit beside this phase, so the owner chooses between the two.

### 22g.2 Reports

- [ ] About a third of the release is kept for reports about v0.11, as in Phase 21. Label `0.12-field`.
- [ ] Every fix has a regression test and a `Fixed` line in the changelog.

### 22g.3 Compatibility

- [ ] `connections.toml` (hops, cloud sign-in) and `saveslot.db` (figures) have new format numbers with `needs = "0.12"` (ADR-096). The stored examples of v0.10 and v0.11 load unchanged.
- [ ] v0.11 refuses the new files with the window that names v0.12, and changes nothing.
- [ ] `workspace.toml`: v0.11 skips a shared data source with a tunnel or cloud sign-in, says which version it needs, keeps the others, and does not delete it on saving. **Test this with v0.11 itself:** if it cannot, that is a fix for v0.11 while it is still being built.
- [ ] New action names are additions. None is renamed.

### 22g.4 Security review

- [ ] A review of 22b to 22d by someone who did not write them: trust in host keys, what is sent before trust, where secrets go, what other users of the computer can reach.
- [ ] `cargo deny check` is clean, or each exception has a reason.
- [ ] Settings' list of network features names tunnels, cloud tools and the overview's reads.

### 22g.5 Release

- [ ] The compatibility matrix gains: two SSH servers for each server engine, SSH agents on the three systems, the cloud services that were tried by hand with their date.
- [ ] The 8-hour soak test runs with an overview open and a tunnel that drops every 20 minutes. Memory, sessions and channels stay flat.
- [ ] Benchmarks within budget, the overview's among them.
- [ ] Release candidates as in Phase 21: `0.12.0-rc.K` until one has no new blockers.
- [ ] Documentation site: the three new pages, and "coming from DataGrip, DBeaver" now covers tunnels.

## Acceptance

1. The parent's acceptance criteria are green on the full matrix.
2. No open `release-blocker`, and no `0.12-field` issue marked as a blocker.
3. Updating from 0.11 keeps every connection, tab and draft on all three systems.

## Candidates for v0.13

Not planned, only written down: SQL notebooks, MySQL and MariaDB to Tier 1, SQL Server or ClickHouse, a proxy in front of the SSH server, own figures in the overview.

## Definition of done

`v0.12.0` tagged and published on all channels; changelog complete; roadmap §14.2 marked shipped.
