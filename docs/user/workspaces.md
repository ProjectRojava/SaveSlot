# Workspaces and files

A workspace is a folder you open in SaveSlot: your project's SQL scripts, together with the
settings the team shares. The settings live in `.saveslot/` inside the folder, so they travel with
your repository. Passwords never do.

## Opening a folder

On the connection list, choose **Open folder…** (or pick a recent one). The folder's name appears
there with a button to close it. Connect to a data source as usual; the folder stays open.

## The Files window

In the main window, **Alt+1** switches the left side between **Explorer** and **Files**. Files
lists the workspace folder, any folders you attach beside it, and your **Scratches**: files kept in
SaveSlot's config folder that belong to no workspace.

Right-click for **New file**, **New folder**, **Rename**, **Move to trash**, **Data source…** and
**Reveal**. Drag a file onto a folder to move it. Deleting always goes to the system trash.

## Editing files

Double-click a file to open it. **Ctrl+S** saves, **Ctrl+Alt+S** saves as a new file, and Ctrl+S
in an ordinary console offers to make it a file. A file is written only when you save it, with the
line endings and byte-order mark it had.

- Unsaved text is kept and comes back if SaveSlot closes or crashes. Closing the tab asks first.
- If a file changes on disk, an unchanged tab reloads it. A tab with your own changes says so and
  asks before replacing what is there.
- A file deleted or renamed by another program keeps its text in the tab; saving asks first.
- Files larger than 8 MiB, and files that are not UTF-8, are not opened.
- A link inside the workspace that points outside it is not written through.

## Which data source a file is for

Right-click a file or folder and choose **Data source…**, or use the button in the editor's
toolbar. Choose a workspace data source, a database and a schema. A field left empty is taken from
the folder above, so one setting on a folder covers everything in it.

- The database and schema are set up for the console; the schema is set before the first statement.
- A file mapped to a **data source you are not connected to does not run**. The banner above it
  offers to switch.
- Renaming or moving a file in the Files window takes its mapping along. Renaming it with another
  program does not: it then follows its folder.

A mapped file also does not run when its workspace is not open (SaveSlot reads the folder's
`workspace.toml` to tell), or when that file cannot be read. In a workspace, the Files window does
not change anything through a link that leads outside the folder.

## Workspace data sources

When a folder is open, the connection form asks where to save: **This computer** or **This
workspace**. A workspace data source is shared with everyone who opens the folder.

- Its password stays in your own keychain. Each person is asked once. If somebody changes where the
  data source points (host, port, database, user, route or TLS settings), you are asked again, so a
  stored password is never sent somewhere new.
- A workspace data source cannot carry a startup script, extra `SET` statements, client
  certificates, or a password taken from a command, a variable or a password file. Keep such a
  connection on your computer.
- It may mark itself read-only or production. It cannot remove a tag you set.

## Sharing a DDL folder

A [DDL folder](connections.md#ddl-folders) inside the workspace can be a workspace data source. Say the workspace is `shop` and its files are in `shop/db`. Add a **DDL folder** data source for `shop/db` and choose **This workspace** under **Save in**. The shared file stores it as `db`, so it works on every computer.

- The folder must be inside the workspace folder. A link that leads outside is not read.
- Map files or folders to it with **Data source…**, as for any data source. They complete and check names against the folder.
- They never run. When you are connected elsewhere, the banner above the file offers to switch.
- Changing the path or dialect of a shared data source makes it a new one: its console drafts and bookmarks are not shown until you change it back.
- SaveSlot 0.9 does not know DDL folders. Once the workspace holds one, 0.9 cannot change the workspace's shared settings.

## Local history

SaveSlot keeps earlier versions of every file and console, apart from Git: when you save, when you
run, when another program changes a file, every few minutes while you type, and before something
rewrites a file. The clock button in the editor's toolbar, or **Local history** on a file or folder
in Files, lists them.

- Select a snapshot to see what changed since. **Compare from here** compares two snapshots.
- **Restore** puts it back. What was there is kept first, so a restore can be undone.
- **Name…** labels a snapshot. Named snapshots are never deleted for age or size.
- A folder's history includes files that have been deleted: restore one to bring it back.

**Settings → History** sets how often the timed snapshot is taken (5 minutes), how long they are
kept (30 days) and how much space they may use (200 MiB). They stay on your computer, in
SaveSlot's own database.

## Git

When the workspace folder is in a Git repository, SaveSlot shows what changed. It only reads the
repository: commit, pull and branch with your usual Git tool.

- In Files, a changed file is coloured and marked **A** (added), **M** (modified), **D** (deleted
  from the index) or **U** (untracked). Ignored files and folders are greyed. A deleted file has no
  row.
- In the editor, bars in the margin mark added, modified and deleted lines against the last commit,
  as you type. The compare button in the toolbar shows **Diff with HEAD**.
- The status bar shows the branch, or a short commit id when `HEAD` is detached.

The status is read again when files change and when you come back to the window.

Limits: submodules are not examined, and settings in the repository's own `.git/config` are ignored,
so that a folder from someone else cannot run a program on your computer. Filters in your own Git
configuration (Git LFS, say) still run, as they do for `git`. If a repository cannot be read, the
status bar says so and nothing else changes.

## Shared settings

These files in `.saveslot/` are laid over your own, setting by setting:

| File | What it sets |
|---|---|
| `code-style.toml` | [formatting](formatting.md) |
| `inspections.toml` | [inspections](inspections.md) |
| `templates/*.toml` | live templates |
| `extractors/*.jinja` | [extractors](extractors.md) |
| `virtual.toml` | virtual foreign keys and columns of workspace data sources |

A file that cannot be read is reported and left out; yours still apply. A workspace never changes
your guard rails, confirmations or other settings.

## Run configurations

A run configuration keeps how you run a script under a name: the SQL file, the data source,
database and schema, the transaction mode, whether to stop when a statement fails, and values for its
[parameters](query-parameters.md).

**To make one,** set up a tab the way you want it to run, then open the menu beside **Run** in the title
bar and choose **Save this tab as a configuration…**. **Edit configurations…** lists them all, to
change, duplicate or delete. Both are also in Find action.

From a console, the configuration gets **its own copy of the script**: a SQL file with the
configuration's name, in **Scratches** or, when you save it in this workspace, in the workspace folder.
**Runs** shows which. The file is made when you press **Save** and never replaces another one. You can
then change or close the console; the configuration is not affected. To change what it runs, open the
file and edit it.

**To run one,** choose it in that menu, or type its name in [Search everywhere](search-and-navigation.md).
The button beside the menu runs the one you used last. SaveSlot opens the script's tab, applies the
settings to it and runs all of it, with the text you see in the tab, saved or not. Guard rails and the
confirmation on production work as always.

- **Save in** keeps it on **This computer** or in **This workspace**. Only a file of the folder and a
  data source of the workspace can be shared. The dialog says what does not fit.
- **Database and schema** may stay empty: then what the file or its tab says is used.
- **As the connection** is the transaction mode a new console starts with.
- **Parameters:** a value is used without asking. An empty field means you are asked each time, and
  **NULL** is a value of its own. Parameters named like a password, token or key are never saved, not
  even their name; you are asked on every run.
- If you are connected to another data source, SaveSlot offers to switch. It then shows the script and
  runs nothing: press Run again when you are ready.
- One that cannot run stays in the list and says why. If its file is gone, choose another with **Choose
  file…**, or take the script of the tab in front with **Use the script in …**. Both show the change
  in the dialog first; press **Save** to keep it.
- Renaming or moving a file in the Files window takes its configurations along; another program's rename
  does not. Before you move a file to the trash, SaveSlot names the configurations that use it.
- Renaming a configuration does not rename its file, and deleting it leaves the file.

What somebody else shared can never make a run less safe. On a connection tagged production,
Auto-commit becomes Smart, the run stops at the first error, and values that are pasted into the SQL (`${name}`) are shown before they run.

Files over 8 MiB cannot run this way; see [Run a SQL file](run-sql-file.md).

## What to commit

Commit `.saveslot/`, with `run.toml`, which holds the shared run configurations. Its own
`.gitignore` leaves out `.saveslot/local/`, which holds what is only yours. SaveSlot refuses to
write anything that looks like a password or key into the folder.

A workspace written by a newer SaveSlot, or a `workspace.toml` that does not parse, is read as far
as possible and never overwritten.
