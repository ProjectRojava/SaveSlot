# ADR-089: Workspaces, local history, search and Git as built

Status: accepted for phases 17b to 17e. [ADR-085](ADR-085-workspaces.md) holds the design; this
records what building it decided, and where it went further.

## Workspaces and files

- **In memory a workspace data source is known by `secret_key`**, not by its id in the file. The key
  also covers the CA path and a SQLite file path, so password, history, drafts and cached objects
  never follow a changed target. Editing a target therefore starts its history afresh.
- **A shared data source carries less than a saved connection**: no TLS client certificate or key,
  and no `options` except `--cluster=`. A stranger's file must not make your certificate sign for
  their host, or change server settings. An edit that would add one, or a startup script, is
  refused rather than stripped.
- **Saving writes through your own symbolic links, never through one that leads out of the
  workspace folder.** Attached folders and Scratches are yours, so their links are followed.
- **A mapping is by path.** Renaming or moving in the Files window takes it along; doing so outside
  SaveSlot does not. A mapping naming a data source the workspace lacks refuses to run.
- **A mapped file never runs on whatever happens to be connected.** When its workspace is not the
  open one (after a restart, or once closed), the file's own `workspace.toml` is read, and a file it
  binds to a data source refuses to run. An unreadable `workspace.toml`, or a `source` that is not
  an id, refuses too. A mapped database and schema are applied when the mapping changes, so a
  database picked by hand stays.
- **Unsaved text is kept in `saveslot.db` with a hash of what it was typed over**, so a restart
  knows the file moved on.

## Local history

- Snapshots are stored once per content in `saveslot.db`, under `file:<path>` or
  `console:<profile>/<number>`. Named snapshots are never pruned.
- Opening a file keeps what it held, so the state before the first edit can be restored.

## Index, search and bookmarks

- Hidden files and links are not indexed; only `.sql` files are parsed. Only the workspace folder
  is indexed, not attached folders. The cache is written only when `.saveslot/` exists, so opening
  a folder writes nothing.
- **A statement's label leaves out string literals and stops at words such as `password`**, since
  the index is cached on disk.
- Find usages extends the window of phase 15h rather than adding a dockable panel. Files mapped to
  another data source or database are left out. Database sources are listed and never rewritten.
  Open tabs are rewritten in the editor and left unsaved.
- **A bookmark never stores the line's text** (SQL can hold secrets). Lines are followed with a line
  diff while the tab is open; a file changed while closed keeps its numbers.

## Git

- `gix` 0.90.0, read-only, off the UI thread, one status read at a time. It runs when the folder is
  opened, when the watcher reports a change (`.git` included) and when the window is used again.
- **Every configuration section that comes from the repository is left out**, whoever owns the
  folder. Reduced trust alone (ADR-085) is not enough: a `safe.directory` entry can raise it back
  to full, and a repository's `filter.<name>.clean` would then run. The cost is that a
  repository's own `core.autocrlf` or `core.excludesFile` is not read.
- Submodules are not examined (they have configurations of their own). The repository is the one
  of the first `.git` found walking up from the workspace.
- A deleted file has no row in Files, which lists what is on disk. Folders are not coloured, except
  ignored ones.
- A repository that cannot be read shows "Git: not readable" in the status bar, with the reason in
  its tooltip, and no markers.
