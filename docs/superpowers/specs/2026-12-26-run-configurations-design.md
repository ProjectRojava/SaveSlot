# Run configurations

> What this says about consoles was changed before the release: see
> [A run configuration keeps its own script](2026-12-26-run-configuration-scripts-design.md).

Phase 17g (RUN-9). Size: a project. It adds one new file in two places, a menu in the title bar, a
dialog, and entries in Search everywhere.

Decisions marked **(owner)** were made by the owner. The rest are our calls, open to correction.

## Intent

Some scripts are run again and again: a monthly report, a clean-up, a check before a release. Each
time, people pick the data source, the schema and the transaction mode, and type the same values. A run
configuration keeps all of that under a name, and a team can share it with the folder.
(Assumption: the phase doc gives the goal, "named, shareable ways to run a script"; the examples are ours.)

## Goals

- Run a saved configuration with one click, or from Search everywhere.
- A run does exactly what running the file by hand with the same settings does.
- Configurations in a workspace work on a colleague's computer, with only passwords to enter.
- A shared configuration can never make a run less safe than the user's own settings.

Not goals: running in the background, files over 8 MiB, schedules, chains of configurations, a dry run
from a configuration, running from a command line.

## Approaches

1. **In the editor (owner).** The run opens the file's tab, applies the settings and runs all of it.
   Results, parameters, transaction modes, guard rails and query history are already there. Limit:
   files up to 8 MiB.
2. **In the background,** with the runner behind **Run SQL script…**, as the phase doc says. Any size,
   but no parameters, no results, no transaction modes, and only part of the guard rails.
3. **Each configuration chooses.** Covers both; twice the work, and half the settings apply to only one.

Larger files stay with **Run SQL script…**.

## What a configuration holds

| Setting | Notes |
|---|---|
| Name | Unique within its place, not empty |
| Saved in | This workspace or this computer |
| Runs | A file, or a console (this computer only) |
| Data source, database, schema | Database and schema may be left empty: then the file's own settings apply, or the tab's |
| Transactions | **As the connection** (the default), Auto-commit, Manual or Smart |
| Stop when a statement fails | On by default |
| Parameter values | Per name: a value, NULL, or nothing, which means "ask each time". An empty text cannot be kept: an empty field means "ask" |

**Two places, two files.** `.saveslot/run.toml` in a workspace, and `run.toml` in the config folder.

- A shared configuration names a file inside the workspace and a workspace data source. Files in attached
  folders, scratches, consoles and connections of this computer can only be used by a personal one.
- Moving a configuration to the workspace is refused if any of that does not fit, and the dialog says what.
- A personal one that names a file or a data source of a workspace belongs to that workspace and is only
  listed while it is open. The others are always listed.
- A data source is kept by its id in its own file, not by the key passwords use, which changes with the
  server's address.
- A console is found by its connection and the number its draft has. That number can go to a new console
  after a restart. So closing a console also takes it out of its configurations: they stay in the list,
  broken, and can never run a different console.

```toml
format = 1

[[configuration]]
id = "5d0c…"
name = "Monthly report"
file = "reports/monthly.sql"
source = "9a41…"
database = "shopdb"
schema = "sales"
transactions = "smart"
stop-on-error = true

[configuration.values]
month = "2026-12"
region = { null = true }
```

The personal file has `version` and `needs` like the others beside it, and joins the check for files of a
newer SaveSlot (ADR-096). Both files are changed one entry at a time on a fresh read, so comments, unknown
keys and a colleague's changes stay. A file that cannot be read is reported and never overwritten.

## Screens

**Title bar (owner: as drawn).** A split button left of the search button. The button runs the
configuration used last in this workspace (or without one), and shows its name; before the first run, or
if that one is gone, it says **Run…** and opens the menu. The menu lists **This workspace** and **This
computer** apart. One that cannot run keeps its place, with a warning sign and the reason. Below: **Save this tab as a configuration…** and **Edit
configurations…**. Without a configuration, only those two are there. The tab's own **Run** is unchanged.

**Edit dialog.** On the left the list, with new, duplicate and delete (which asks). On the right the
settings above on one page. Under **Parameters** stand the names found in the file, each with a value
field, a **NULL** box and what happens: "saved", "asks each time", or "never saved". A value whose
parameter is no longer in the file is shown as unused and can be removed. Buttons: **Cancel**, **Save**,
**Save and run**.

**Save this tab as a configuration…** opens the dialog filled in from the tab: file, data source,
database, schema, mode, stop on error, and the values used last, except those never saved. A console is
offered **Save as file first…** if a workspace is open.

**Search everywhere and Find action** list "Run <name>" with its data source.

**Commands:** run the last configuration, open the menu, save this tab, edit. They are on the Keymap page
without a shortcut in any preset.

## What a run does

In this order. The first step that fails stops it, says why, and nothing has run.

1. The file or console and the data source still exist.
2. You are connected to that data source. If not: "Monthly report runs on shop (staging). You are
   connected to shop (local). Nothing has run." **Switch** disconnects, with the usual questions about
   unsaved work, connects, and opens the file with the configuration chosen. It does **not** run; you
   press Run again.
3. The file opens in its tab, or the open tab is used **with its unsaved text**, as by hand.
4. The tab is free: no statement is running and no transaction is open. The settings could not be applied
   to a session with open work.
5. A file mapped to another data source does not run, as today. The dialog warns about this when saving.
   To run one file on several data sources, leave it unmapped.
6. Database, schema, mode and stop on error are set on the tab, visibly, and stay there afterwards. A
   schema of the configuration wins over the one the file is mapped to, which would otherwise be set
   again before the run. The file's mapping itself is not changed.
7. Parameters: if every one has a value, no dialog. Otherwise the usual one, filled in: the
   configuration's value first, then the one used last. Values typed there
   are remembered for the tab as today, and are not written into the configuration.
8. The whole text runs through the guard rails and the production confirmation, unchanged.

## Safety

- **Secrets.** A parameter whose name looks like a secret is never written, not even its name, and is
  asked for on every run. The check is the one the parameter dialog uses, joined with the one for
  workspace files, so the two cannot disagree. A value that looks like a key, or a URL with a password,
  is refused with the parameter's name.
- **Shared configurations are somebody else's input** (ADR-085):
  - On a production connection, Auto-commit becomes Smart, and the output says so. The tag counts whether
    it is yours or the file's.
  - A `${name}` value is SQL text, so the parameter dialog always shows it with the final statement.
  - They cannot change guard rules, confirmations, read-only or timeouts.
  - Nothing ever runs because a folder was opened, a file changed, or a connection was made.
- **Read-only connections and DDL folders** refuse as they do today. A DDL folder cannot be chosen.

## Where changes come from outside

- Renaming or moving a file in Files takes its configurations along, as it does its data source. Another
  program's rename leaves the configuration broken until its file is chosen again.
- `.saveslot/run.toml` is read again whenever the menu, the search or the dialog opens, and before a run,
  so a pull needs no restart. If the configuration changed since the menu was opened, the new one runs
  only after you choose it again. Saving one that was changed or deleted meanwhile asks first.

## Tests

- Pure: round trip of the file, with unknown keys and comments; a secret name or value never reaches the
  text (property test); what a shared configuration may not hold; Auto-commit on production.
- UI: run from the title bar and from search; missing file, console and data source; the wrong data
  source runs nothing, before and after the switch; production still confirms; open transaction refuses;
  unsaved text is what runs; `${name}` from a shared file is shown; a closed console's number given to a
  new console runs nothing; the configuration's schema wins over the file's.
- Two machines: extend the existing two-machine workspace test: a configuration made on one runs on the
  other.
- On PostgreSQL, CockroachDB, MySQL and MariaDB with the test servers, and on SQLite: a run gives the same
  result, output and history entry as the same settings by hand.

## Documents

ADR-101 (running in the editor; what a shared configuration may not do), `docs/user/workspaces.md` and
`docs/user/run-sql-file.md`, the term *run configuration* in `CONTEXT.md`, and the changelog. The phase doc's
"existing script runner" gets a note that points to the ADR.

## Left to the builder

Names of types and commands, the icons, where the last-used configuration is kept (this computer, never the
workspace), and how the title bar shortens a long name.
