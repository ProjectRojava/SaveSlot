# Phase 17b: Workspaces and files

| | |
|---|---|
| **Parent** | [Phase 17](phase-17-workspace.md) §17.2 |
| **Depends on** | 17a (ADR-084) |
| **Unblocks** | 17c, 17d, 17e, 17f, 17g |
| **Size** | L |

## Goal

Open a folder and it becomes a workspace: `.sql` files are edited and saved on disk, each bound to a data source, the workspace carries its own data sources and settings, and it opens the same way on a second machine with only passwords asked for (WS-1–WS-3, CN-2). Without a workspace, SaveSlot keeps working exactly as before.

## Work

- [ ] **Open folder → workspace.** Recent workspaces on the start screen; closing returns to "no workspace" mode, where everything is user-level as today.
- [ ] **Files tool window:** a tree with create, rename, move and delete (to the OS trash), drag and drop, reveal in the OS file manager, attach external folders. File operations are guarded like other destructive paths when a file has unsaved changes.
- [ ] **Editing files.** A `.sql` file opens in the console editor with save, save as, external-change detection (reload or keep, never silent overwrite) and unsaved markers; console drafts stay as they are.
- [ ] **File ↔ data source mapping** per file or folder, inherited by children: data source, database, schema. Shown and changed in the editor toolbar; changing it rebinds the analysis context. Stored in `workspace.toml`.
- [ ] **Workspace data sources** defined in `workspace.toml` without secrets; secrets in the keychain keyed by workspace and data source id (ADR-084). Merged with global data sources in the explorer with a scope badge; on a new machine they appear and ask for the password on first connect.
- [ ] **Secret check** on every write to `.saveslot/` (ADR-084): a refused write names the file and key and leaves the old file untouched.
- [ ] **Scratch files:** any language, stored in the config folder, listed in Files under "Scratches".
- [ ] **Workspace scope** for code style, inspection profiles, templates, extractors and virtual keys becomes active as a layer after the user's (CU-7).

## Tests

- Unit and property: `workspace.toml` round trip and migrations, unknown keys kept; secret detection over a corpus of positive and negative strings; mapping inheritance.
- Integration: a workspace written on one "machine" (temp config folder A) opens on another (B) with data sources, mappings, code style and virtual keys intact and only passwords missing.
- UI: Files operations (create, rename, move, trash), save and external change, mapping change rebinds analysis.

## Acceptance

Parent criterion 1, except run configurations (17g): a workspace committed to Git opens on a second machine with data sources, mappings, code style and virtual FKs intact; only passwords are requested; the secret check blocks writing a password into `.saveslot/`.

## Docs

`docs/user/workspaces.md` started: opening a folder, files, mappings, workspace data sources, scratches, what is safe to commit.
