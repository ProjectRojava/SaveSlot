# Phase 17h: Import data sources from other tools

| | |
|---|---|
| **Milestone** | v0.10.0 (moved from v0.9, not started there) |
| **Parent** | [Phase 17](../v0.9/phase-17-workspace.md) §17.7 |
| **Depends on** | — (profiles as they are; MySQL profiles once 16b lands) |
| **Unblocks** | — |
| **Size** | M |

## Goal

People moving from DBeaver or DataGrip bring their connections in one step, without SaveSlot ever reading or storing their passwords (CN-15).

## Work

- [ ] **Readers** (pure, `saveslot-core` or `saveslot-store`): DBeaver `data-sources.json`; DataGrip `dataSources.xml` and `dataSources.local.xml`. Hosts, ports, databases, users, proxy settings, TLS settings, folders and colours where they map; SSH settings read and reported as skipped until SSH tunnels exist. Engines SaveSlot does not support are listed, not imported.
- [ ] **Never passwords:** saved or encrypted passwords in the source files are not read into memory beyond parsing past them, never decrypted, never stored.
- [ ] **Import dialog:** pick the file (or the tool's default location), preview the profiles with a tick each, choose global or workspace scope, import. A mapping report lists every skipped item and why.
- [ ] Names that collide with existing profiles get a suffix; nothing existing is overwritten.

## Tests

- Unit: reader fixtures from both tools (several versions each), including unsupported engines, SSH, TLS with certificates, folders and broken files.
- UI: preview, partial import, mapping report, collision naming.

## Acceptance

Parent criterion 7, adjusted for SSH not existing yet: importing a DBeaver and a DataGrip config creates data sources with their TLS and proxy settings and no passwords; SSH settings appear in the mapping report.

## Docs

`docs/user/connections.md`: importing from DBeaver and DataGrip.
