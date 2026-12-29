# ADR-085: Workspaces

Status: (Phase 17a). The owner accepts it before Phase 17b starts; the points under [To decide](#to-decide) are the ones most worth a look.

## Context

Phase 17 makes SaveSlot a place where SQL projects live: a folder of scripts, bound to data sources, committed to Git. A file that travels in Git is also a file somebody else wrote, so the format has to be safe to open from a stranger as well as convenient to share.

"Workspace" already names the main window in code (`saveslot-app::workspace`, key context `Workspace`).

## Decisions

### Name

The new concept is the **workspace**, in the UI, the docs and the code. The main window's module and key context are renamed in 17b before any workspace code is added: `saveslot-app::workspace` becomes `main_window`, `CTX_WORKSPACE` (`"Workspace"`) becomes `CTX_MAIN_WINDOW` (`"MainWindow"`). Key bindings in `settings.toml` name actions, not contexts, so no user setting changes.

The alternative, calling it `project` in code and "workspace" on screen, keeps the rename out but breaks the rule that code, UI and docs use one word.

### Layout

```
<folder>/
  .saveslot/
    workspace.toml      format, workspace id, data sources, file and folder mappings, layout reference
    virtual.toml        virtual foreign keys and columns of the workspace's data sources
    run.toml            run configurations
    code-style.toml
    inspections.toml
    templates/
    extractors/
    local/              per-user state, never committed: file index, open tabs, layout
    .gitignore          written by SaveSlot, ignores local/
```

- Mapping paths are relative to the folder, use `/`, and may not leave it (`..` and absolute paths are refused). Symbolic links that point outside the folder are not written through.
- Attached external folders are per user (the config folder), because an absolute path does not travel.
- `virtual.toml` of the config folder stays where it is, for global data sources. The workspace file holds only those of workspace data sources.

### Versions, writing and unreadable files

- Every file has `format = 1`, and is written atomically.
- Keys SaveSlot does not know are kept on rewrite (`toml_edit`, already in the dependency tree).
- A file with a newer `format` is read as far as it can be and **not written**.
- A file that cannot be read is reported with its line, its defaults apply, and it is **not written and not moved**. This differs from `settings.toml`, which is moved aside: a committed file with a merge conflict in it must stay where Git left it.

### Secrets and what a committed file may do

A workspace is data. Opening one connects to nothing and runs nothing.

- **No secrets.** Every write under `.saveslot/` is checked, unknown keys included: a key that names a password, secret or token, a URL with a password in it, a PEM private key or a cloud access key refuses the write, naming the file and the key, and leaves the old file as it was. The same check on reading ignores such a value and warns.
- **Password sources.** A workspace data source may use the keychain, ask every time, or ask once per run. It may not use a password command, an environment variable, `~/.pgpass` or `~/.my.cnf`: a committed file that names both the source of a secret and the host it is sent to could take the secret. A user who wants one of those sets it for themselves, in the config folder.
- **No SQL or programs.** A workspace data source carries no startup script and no extra `SET` lines; run configurations run only when the user runs them; nothing in the folder names a program to start.
- **Safety settings** stay the user's. The workspace layer covers code style, inspections, templates and extractors, never `settings.toml` (guards, confirmations). A workspace data source may mark itself read-only or production, and may not clear a tag the user has set.
- **Keychain binding.** A stored password is keyed by workspace id, data source id **and the connection target** (engine, host, port, socket, database, user, proxy, TLS mode). The ids are in the committed file and can be copied into another one; if any part of the target differs, SaveSlot asks again instead of sending the stored password somewhere new.
- **Per-user choices** about a workspace (its password sources, what was approved) live in the config folder, not in `.saveslot/local/`: a folder received from someone can contain a `local/` of its own, whatever `.gitignore` says.

### Scopes

The workspace is a new layer appended after the user's config folder in `saveslot-lang::layers` (ADR-073, CU-7). Callers do not change.

### Consoles and files

- An open `.sql` file is saved to disk when the user saves. It is not a console draft: nothing of it goes to `saveslot.db` except, while it has unsaved changes, a recovery copy that is deleted on save.
- A change on disk reloads an unmodified tab and asks for a modified one. Saving over a file that changed underneath asks first.
- Consoles stay drafts in `saveslot.db`, inside a workspace or not.
- With no workspace open, everything works as it does today.

### Where the code lives

- `saveslot-core::workspace`: the format, versions, the secret check and mapping resolution. Pure and unit-tested; no file system.
- `saveslot-store`: reading and writing the files, the watcher, the file index and Git status, off the UI thread.
- `saveslot-app`: the Files window and the scope badges.

### New dependencies

| Crate | Version | Features | Note |
|---|---|---|---|
| `notify` | `=9.0.0` | default | Already built into SaveSlot through `gpui-component`. A polling fallback with a warning where watching fails. |
| `gix` | `=0.90.0` | `default-features = false`; `status`, `index`, `excludes`, `parallel`, `sha1` | 59 crates not in `Cargo.lock` today. `cargo deny` not run on them. |

### Git (spike S24: go)

`gix` answers everything 17e needs with no `git` process: status, the blob at `HEAD`, ignore rules and the branch name. Measurements are in [spikes.md](spikes.md#s24-gix-read-only-git-phase-17a-go).

- SaveSlot **never writes under `.git`**, the index included.
- Repositories are **always opened with reduced trust**. With full trust, asking for status runs the `filter.<name>.clean` command in the repository's own config, so a folder from someone else could run any program. Reduced trust stops that (measured). Filters in the user's own Git config (Git LFS, say) still run, as they do for `git`.
- Status runs off the UI thread and can be cancelled. **Budget** on a 10,000-file repository: 100 ms warm, 500 ms when every file has to be hashed again.

### PL/pgSQL debugger (spike S25: not run)

**Decided in v0.10 by [ADR-106](ADR-106-recorded-runs.md):** SaveSlot records a run and replays it, without the extension. What follows is kept as history.

No decision for 17l. `pldbgapi` is not on the test servers and installing it needs a download. Whatever is decided later, only **pldebugger 1.11 or newer** (extension 1.2) is acceptable: older versions let any role attach to another role's debug session and run SQL as that role (CVE-2026-145349). See [spikes.md](spikes.md#s25-pldbgapi-phase-17a-not-run).

## To decide

1. **The rename** of the main window, or `project` in code instead.
2. **Password sources:** the ban on command, environment and file sources for workspace data sources is stricter than the phase plan asked.
3. **Unreadable committed files** are left in place, not moved aside as the phase plan said.
4. **S25:** whether to install `pldebugger` on a test server, and so whether the debugger stays in v0.9.

## Consequences

- 17b starts with a mechanical rename.
- A workspace data source asks for its password again after its target is edited.
- A team that relies on a password command configures it once per person.
