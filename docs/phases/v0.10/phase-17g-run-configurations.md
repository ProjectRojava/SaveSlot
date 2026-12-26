# Phase 17g: Run configurations

| | |
|---|---|
| **Milestone** | v0.10.0 (moved from v0.9, not started there) |
| **Parent** | [Phase 17](../v0.9/phase-17-workspace.md) §17.6 |
| **Depends on** | 17b |
| **Unblocks** | — |
| **Size** | M |

## Goal

Named, shareable ways to run a script: which file, against which data source and schema, with which parameter values and transaction mode, one click from the toolbar (RUN-9).

## Work

- [ ] **Model:** name, target (a file; a console's script is saved as one, see [ADR-101](../../decisions/ADR-101-run-configurations.md)), data source, database and schema, parameter values (never secrets; the secret check applies), transaction mode, stop-on-error. Pure, round-trip tested.
- [ ] **Storage:** `.saveslot/run.toml` inside a workspace; the config folder outside one (user scope).
- [ ] **Run** from a toolbar dropdown, Search Everywhere and Find Action; a run goes through the existing script runner, guards and production confirmation, never around them. (Changed: it runs in the editor, not with the script runner; see [ADR-101](../../decisions/ADR-101-run-configurations.md).)
- [ ] **Editor** dialog: create, duplicate, edit, delete; a configuration whose data source or file is missing says so and does not run.

## Tests

- Unit and property: `run.toml` round trip and migration; secret check refuses a password value.
- UI: run from the dropdown and from Search Everywhere; a production data source still confirms; a missing file refuses.

## Acceptance

Run configurations survive the parent criterion 1 round trip (a second machine opens and runs them); a run behaves exactly as running the file by hand with the same settings.

## Docs

`docs/user/run-sql-file.md` and `docs/user/workspaces.md`: run configurations.
