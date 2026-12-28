# Phase 17h: Import data sources from other tools

| | |
|---|---|
| **Milestone** | v0.10.0 (moved from v0.9, not started there) |
| **Parent** | [Phase 17](../v0.9/phase-17-workspace.md) §17.7 |
| **Depends on** | — (profiles as they are; MySQL profiles once 16b lands) |
| **Unblocks** | — |
| **Size** | M |

**Design:** [Import connections from other tools](../../superpowers/specs/2026-12-26-import-connections-design.md) · **Plan:** [build plan](../../superpowers/plans/2026-12-26-import-connections.md)

## Goal

People moving from DBeaver, DataGrip or Beekeeper Studio bring their connections in one step, without SaveSlot ever reading or storing their passwords (CN-15).

## Work

- [x] **Readers** (pure, `saveslot-core`; finding and reading the files in `saveslot-store`): DBeaver `data-sources.json`; DataGrip `dataSources.xml` and `dataSources.local.xml`; Beekeeper Studio's `app.db`. Hosts, ports, databases, users, proxy settings, TLS settings, folders and colours where they map. A connection through SSH is listed but not ticked until SSH tunnels exist. Engines SaveSlot does not support are listed, not imported.
- [x] **Never passwords:** saved or encrypted passwords in the source files are not read into memory beyond parsing past them, never decrypted, never stored. DBeaver encrypts user names with them, so those are typed in the preview.
- [x] **Import dialog:** pick the file (or the tool's default location), preview the profiles with a tick each, choose global or workspace scope, import. A report lists every skipped item and why.
- [x] Names that collide with existing profiles get a number; nothing existing is overwritten. A target the user already has is listed, not imported: the connection list never holds two entries for one target.

## Tests

- Unit: reader fixtures from the three tools (several versions each), including unsupported engines, SSH, TLS with certificates, folders and broken files.
- UI: preview, typing missing users, partial import, report, collision naming.

## Acceptance

Parent criterion 7, adjusted for SSH not existing yet: importing a DBeaver, a DataGrip and a Beekeeper Studio config creates data sources with their TLS and proxy settings and no passwords; SSH settings appear in the report.

## Docs

`docs/user/connections.md`: importing from DBeaver, DataGrip and Beekeeper Studio.

## Checked at the v0.10 freeze (2026-12-27)

Readers: `saveslot-core/src/foreign/*_tests.rs`, whose examples are written in the tests and not taken from installed tools. Dialog: `saveslot-app/src/import_connections_ui_tests.rs`. Acceptance met, SSH settings in the report only.
