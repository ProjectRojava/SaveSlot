# A run configuration keeps its own script

A small to medium change to [run configurations](2026-12-26-run-configurations-design.md), which are not
released yet. Decisions marked **(owner)** were made by the owner. The rest are our calls, open to
correction.

## Intent

A configuration saved from a console is tied to that console. Close it and the configuration is broken:
"Its console was closed", with no way forward. Worse, it runs whatever the console holds at that moment,
so a console reused for a `DELETE` makes "Monthly report" run the `DELETE`.

A configuration should run what was saved, whatever happens to the tab it came from, and offer the repair
when something is missing.

## Goals

- Closing or editing a console never changes or breaks a configuration.
- Every script a configuration runs can be seen, opened and edited like any other file.
- One that cannot run offers the way out in the same dialog.

**Not goals:** updating a configuration's script from the console it came from (open its file and edit
that); copying the file of an existing configuration into the workspace; restoring text of closed consoles;
any change to guard rails, confirmations, parameters or switching data sources.

## Approaches

What a configuration runs after its console was edited: **the saved script (owner)**, not the console's
text of the moment and not a question on each run. Where that script is kept:

1. **As a file (owner).** In Scratches or the workspace folder. Editing, local history, search and moves
   exist already, and a configuration then always runs a file. It can be deleted in Files, so we warn there.
2. **Inside the configuration.** Nothing to lose, but SQL gets a second, poorer editor in the dialog, and
   long scripts make the shared `run.toml` hard to review.
3. **Hidden in SaveSlot's database.** Safe from accidents, but cannot be seen, searched or shared.

## Saving from a console

**Save this tab as a configuration…** opens the dialog as today. For a console, **Runs** shows the file that
will be made:

```
Name      test_query
Save in   This computer
Runs      Scratches/test_query.sql   [Choose file…]
          A copy of console 1. Later changes there do not affect it.
```

- The text is copied when the dialog opens. The parameters shown are those of that copy.
- **This computer** puts the file in Scratches; **This workspace** puts it in the workspace folder. The line
  follows the choice and the name until the first save.
- The file name is the configuration's name with `.sql`, without what a file name cannot hold. If it is
  taken, a number is added (`test_query-2.sql`). A file that is there is never overwritten.
- Nothing is written until **Save** or **Save and run**. The file is written first, then the configuration.
  If the second fails, the new file is removed again and the dialog says why.
- An empty console, or a text over 8 MiB, is refused with the reason.
- A folder in the workspace may be set to another data source, which would refuse the run. The dialog
  shows the existing warning for the new file's place, before saving.
- The console stays a console, with its text, title and session. **Save and run** opens the file in its own
  tab and runs it there.
- Renaming a configuration later does not rename its file, and deleting it leaves the file, as today.
- **Save as file first…** goes: there is nothing left for it to do.

A tab that shows a file is not copied. The configuration runs that file, as today.

## Running

Always a file, as for files today. If its tab is open with unsaved edits, the run uses the text in that
tab and brings the tab to the front. This is ADR-101's rule and does not change.

## When it cannot run

For a missing script (file gone, or none named), the dialog says what is missing and offers the repair:

```
test_query cannot run
Scratches/test_query.sql is not there any more. Choose another script, or put the file back.

        [Cancel]  [Edit…]  [Choose file…]  [Use the script in Console 1]
```

- **Use the script in …** names the tab in front. It is there only when that tab holds a script and is on
  the configuration's data source. A console is copied as above; a file is used itself.
- Both repairs open the edit dialog with the new script filled in and everything else kept. Nothing is
  saved or run until the user presses the button there.
- In the edit dialog, **Runs** offers the same two when the script is missing.
- Other reasons (the data source is gone, the file leads out of the workspace) keep **Cancel** and **Edit…**.

## Deleting a script in Files

**Move to trash** also says which configurations run the file: "The run configuration test_query runs this
file and will stop working." With several, or a folder, it names up to three and counts the rest. Deleting
is still allowed, and restoring the file from the trash repairs them.

## What goes away

A console as something a configuration can run: the `console` key of `run.toml`, taking closed consoles out
of configurations, and following a console that becomes a file. An entry with `console`, which only
development builds wrote, is listed as having no script and gets the repair above. Saving it drops the key.
Console numbers are still never reused: local history is kept under them.

## Tests

- Pure: file names from configuration names (slashes, leading dots, reserved Windows names, only symbols,
  very long, not ASCII); a taken name gets a number; an entry with `console` loads as one without a script,
  and other keys and comments stay.
- UI: save from a console, edit it, close it: the saved text runs; cancelling writes no file; a failed save
  leaves no file; an existing file is not overwritten; **This workspace** writes into the folder; the folder
  set to another data source warns; both repairs, and neither saves by itself; the tab in front on another
  data source is not offered; the trash question names the configurations.
- The existing tests for console configurations are replaced, not kept beside these.

## Documents

ADR-101 is changed in place, as the feature is not released: point 10, the console in points 5 and 8, and the
approaches above under "Rejected". `docs/user/workspaces.md`, `CONTEXT.md`, phase 17g and the changelog.

## Left to the builder

Names of types and functions, where the file name rule lives, and the final wording in the style of the app.
