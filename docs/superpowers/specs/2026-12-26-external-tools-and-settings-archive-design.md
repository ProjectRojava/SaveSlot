# External tools and the settings archive

Phase 17k (CU-5, CU-6). Size: a project. Two parts that can be built and shipped one after the other:
external tools first, then the archive, which has to hold them.

Decisions marked **(owner)** were made by the owner. The rest are our calls, open to correction.

## Intent

- **Tools:** run a program of your own on the file, the selection or the data source in front of you, and
  read what it says without leaving SaveSlot.
- **Archive:** take a whole setup to a new computer in one file. Second, give a colleague a setup to start
  from. (Assumption: the phase doc gives the features, not the reasons.)

What would make this a failure even if it works: an import that loses a connection, a password that
reaches a server or a file it was not meant for, or a program that runs because somebody else's file
said so.

## Goals

- A tool is a name, a program, a list of arguments, a folder and a place for its output. It runs from
  **Search everywhere** and Find Action.
- One readable file holds the setup, without passwords.
- An import shows what each section would add and change, and applies the ticked ones, all or none.

## Non-goals

- Tools in a workspace: nothing in a shared folder names a program to start (ADR-085).
- A shortcut for one tool, tools that start by themselves, input typed into a running tool, running a
  tool through a shell.
- Passwords in the archive, encrypted or not. Syncing between computers.
- History, consoles, scratches, bookmarks, diagrams, window sizes and the run configurations of this
  computer: they are work, or point at files of that computer.

## Approaches to importing

1. **Merge by section (chosen by the owner).** The user ticks sections. An import adds and updates, and
   never deletes. What was removed on the old computer stays on the new one.
2. **Replace by section.** A true copy, but connections that are already there are lost.
3. **Tick every item.** Full control, with a long list for every import.

---

# Part 1: External tools

## Setting one up

**Settings → External tools**, a new page, lists the tools. One is added, changed, copied or deleted
there, and saved with the page's **Save** like every other setting.

```
Name             Format with pgFormatter
Program          /opt/homebrew/bin/pg_format                    [Choose…]
Arguments        --keyword-case
(one per line)   2
                 $FILE
Working folder   $FILE_DIR
Output           (•) Background Tasks   ( ) New console
Placeholders     $FILE  $FILE_DIR  $SELECTION  $DATASOURCE_HOST  …
```

- **One argument per line.** There are no quotes to get wrong: a line is one argument, spaces included.
  Empty lines are left out.
- **Program** is a full path or a name. A name is looked for in `PATH`, then in the usual places
  (`/opt/homebrew/bin`, `/usr/local/bin`), since an app started from the Dock has a short `PATH`. It may
  not hold a placeholder.
- **Working folder** is empty or a path, placeholders allowed. Empty means the folder of the file in
  front, then the workspace, then the home folder.
- Names are unique, without regard to capitals.

## Placeholders

| Placeholder | Value | Refused when |
|---|---|---|
| `$FILE`, `$FILE_DIR` | full path of the file in front, and of its folder | the tab in front is not a file |
| `$SELECTION` | the selected text of the editor in front, as one argument | nothing is selected |
| `$DATASOURCE_HOST`, `$DATASOURCE_PORT`, `$DATASOURCE_USER` | as the connection has them | SQLite, a DDL folder, or the field is empty |
| `$DATASOURCE_DB` | the database chosen on the tab, else the connection's; for SQLite the path of the file | a DDL folder |

- Nothing gives the password, and there is no placeholder for it. The form says so.
- `${FILE}` is the same as `$FILE`, for text right behind it: `${FILE}_backup`. `$$` is a dollar sign.
- An unknown name, such as `$HOME`, is refused when the tool is saved, with its name. Nothing expands it.
- Values are put in once. A `$` inside a file name or the selection is only text.
- A placeholder without a value refuses the run and says which one and why. The program does not start.
- With a proxy, host and port are the server's own. The tool does not go through the proxy.

## Running one

- In search a tool is listed by its name, marked "External tool". Like a run configuration (ADR-101,
  point 11), it comes before the actions only when it fits what was typed clearly better, and the second
  click of a double click does nothing. **Run external tool…** opens search with only the tools, and can
  have a shortcut. **Edit external tools…** opens the page.
- **Unsaved changes:** if the tool uses `$FILE` or `$FILE_DIR` and the file in front has some, SaveSlot
  asks: **Save and run** or **Cancel**. A tool must not read an old text unnoticed.
- The arguments are passed as a list, never through a shell. The program gets no input.
- It is a task in **Background Tasks**, which opens with its log if the output goes there. The first line shows the program and
  its arguments, the selection cut after 200 characters. Lines appear as they come, errors included.
  **Cancel** ends the program. What that program started itself may go on; the user page says so.
- There is no time limit. Quitting while a tool runs asks, as for every task.
- **New console:** standard output goes into a new console when the program ends well, up to 8 MiB.
  Nothing in it runs. Errors stay in the task's log. If the program fails, no console opens.
- A program that fails shows a notice with its exit code and **Show output**.
- If the tool changed the file, the tab reloads it as after any change from outside.
- SaveSlot's log records the tool's name and exit code, never arguments or output.

## Where they are kept

`tools.toml` in the config folder, which follows ADR-096 (`version`, `needs`):

```toml
version = 1
needs = "0.10.0"

[[tool]]
name = "Format with pgFormatter"
program = "/opt/homebrew/bin/pg_format"
arguments = ["--keyword-case", "2", "$FILE"]
folder = "$FILE_DIR"
output = "tasks"            # or "console"
```

The name is the identity. Comments and unknown keys stay when SaveSlot saves. An argument that looks like
a password, key or URL with a password is refused by the check that guards workspaces.

---

# Part 2: The settings archive

## What it holds

One TOML file, `saveslot-settings.toml` by default, readable only by the user.

| Section | From | An item is |
|---|---|---|
| Settings | `settings.toml`, only values that differ from the defaults | one setting |
| Keymap | `keymap.toml` | the preset, and one command in one area |
| Code style | `code-style.toml` | one key |
| Inspections | `inspections.toml` | one inspection |
| Live templates | `templates/*.toml` | one file |
| Extractors | `extractors/*.jinja` | one file |
| Themes | `themes/*.json` | one file |
| External tools | `tools.toml` | one tool |
| Data sources | `connections.toml`, with folders; not those of a workspace | one connection |

- Files the user writes by hand go in as their text, so comments survive. The rest are TOML tables.
- It has `version`, `needs` and the SaveSlot version that made it. Its version is frozen with v0.10
  (Phase 18.6).
- **Left out,** besides the non-goals: the folders of the PostgreSQL and MySQL programs, because they are
  places on that computer, and the old `[keybindings]`.
- It holds names of servers, users and paths. The export says so.

## Export

**Settings → Advanced → Export settings…**, also in Find Action. A dialog lists the sections with their
counts, all ticked. A file that cannot be read is named and left out; the rest is exported.

Before anything is written, the whole archive is checked as a workspace file is: names that mean a
secret, URLs with a password, private keys, access keys. The check also looks inside the text of each
file. Startup scripts are also refused when they set a password (`PASSWORD '…'`, `IDENTIFIED BY '…'`).
If something is found, **nothing is written**, and the dialog names the item and what it looks like, never
the value. The user removes it, or unticks that section.

## Import

**Settings → Advanced → Import settings…**, also in Find Action. It is refused, with the reason, while
Settings has unsaved changes. The archive is read (up to 16 MiB) and compared. Nothing is applied yet.

```
Import settings          saveslot-settings.toml · made by SaveSlot 0.10.0

 [x] Settings            3 change
       Theme                    Dark → Light
       Rows per page            200 → 500
 [x] Keymap              12 new · 1 changes                    Show
 [ ] Themes              nothing to import: you have all 2
 [x] Data sources        8 new · 1 changes · 2 the same        Show
       + Shop, live             db.example.com · app · prod
 ---------------------------------------------------------------------
 Look at these first     They start programs, run SQL or read secrets.
 [ ] Tool   Format with pgFormatter     /opt/homebrew/bin/pg_format …
 [ ] Password of "Reports"              op read op://work/reports/password
 [ ] Startup script of "Shop, live"     SET role reporting;

 Nothing of yours is deleted.                    [Cancel]  [Import]
```

- **Per section:** a tick, what is new, what changes (old → new) and how many are the same. A text file
  that changes opens in the comparison view. A section with nothing to do has no tick.
- **Look at these first:** each has a tick of its own, and none is ticked. There is **Tick all**. It holds:
  - every external tool that is new or different;
  - a password taken from a command, an environment variable, `~/.pgpass` or `~/.my.cnf`;
  - startup scripts, extra `SET` lines, server options and client certificates of a new connection;
  - guard rules that allow more than now, and the address of a map server.

  Commands and scripts are shown whole. Without its tick, a connection still comes in, asks for its
  password and has no script. The summary says so.
- **All or none.** SaveSlot compares again on **Import**. If anything here changed since the preview, it
  shows the new preview instead. Then it first copies each file it will change to
  `before-import/<date and time>/` in the config folder (the last five are kept) and writes. If one
  write fails, the others are put back.
- Themes, shortcuts and settings apply at once. An open connection keeps what it has until it connects
  again.
- The summary says what was added, changed and left out, with **Open folder** for the copies.

## Connections

An import must not make a saved password travel, or a connection less careful.

- **Which one is it?** SaveSlot keeps a password under the connection's id. So an id counts only when the
  target (engine, server, port, database, user and proxy; for SQLite and a DDL folder the path) is the
  same as here. Else a connection here with the same target is taken; if there are several, the one with
  the same name, else the first. If there is none, it is **new, with a new id**, and asks for its password
  on the first connect. A name that is taken gets a number. A second one in the archive with the same
  target and name is left out and listed.
- **An update changes** name, folder, colour, time limits and which schemas are shown. It never removes a
  production tag, its own or its folder's, or read-only. TLS, certificates and how it signs in stay as they are here. What it does
  not take over is listed.
- **Files that are not here** (a certificate, a SQLite file, a DDL folder) do not stop an import. The
  preview says "not on this computer".

## Files and names from an archive

An archive is somebody else's input.

- A file name must be a plain name with the right ending: no folders, no name Windows reserves. Two names
  that differ only in capitals are one file.
- The size limits for themes and extractors hold. A template, style, inspection file or theme that cannot
  be parsed is listed with its reason and not imported.
- A file here that is a link is not replaced, and is listed.
- An archive of a newer SaveSlot is refused as a whole, naming the version it needs. A damaged one is
  refused. Unknown keys are listed as not imported.

---

## Rejected

- **A program with one line of text for its arguments.** It needs rules for quotes, which differ between
  systems, and a file name with a space or a quote would break them.
- **A shared Output window,** as the phase plan has it. Each console has its own output, and Background
  Tasks already shows a program's lines with **Cancel**. A second place would do the same.
- **A zip of the files.** It cannot be read or compared at a glance, and the check for secrets would have
  to open it.
- **Skipping what looks like a secret and exporting the rest.** The user would find out on the new
  computer. The export stops and says where it is.
- **Trusting an archive made on this user's own computer.** SaveSlot cannot tell. One look at a list is
  cheaper than one program too many.

## Left to the builder

Where the code goes follows the crates: placeholders, `tools.toml`, the archive's form, comparing and
merging are pure and belong in `saveslot-core`; reading and writing files in `saveslot-store`; running the
program extends the runner for dump and restore in `saveslot-pg`, which needs a working folder; the UI in
`saveslot-app`. Code style, inspections and templates are parsed by `saveslot-lang` and themes by the UI
library, so the app hands in whether each is good.

## Checks

- Pure, with property tests: placeholders (missing values, `$` in values, UTF-8, unknown names); export
  and import give back the same setup; importing twice changes nothing the second time; no import removes
  an item; no import lowers a production tag, read-only or TLS of a connection here.
- An archive with the id of a connection here and another server gets a new id, and the saved password is
  not used.
- A set of secrets, one in each section: every export stops and writes no file, and no message has the
  value.
- A small test program prints its arguments, folder and input: spaces, quotes, empty lines, a name that
  begins with `-`, and stopping it. On Windows also a `.cmd` file.
- UI: ticking sections, the untouched list to look at first, a file changed between preview and import,
  a failed write that puts everything back.

## Docs and decisions

`docs/user/customization.md` gets both parts. ADR-104 for external tools, ADR-105 for the archive. The
phase doc and roadmap change where this design differs: Background Tasks for the Output window, one new
console for the new file, and inspections in the archive.
