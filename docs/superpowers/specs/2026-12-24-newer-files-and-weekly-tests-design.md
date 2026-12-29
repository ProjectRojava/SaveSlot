# Newer files stop SaveSlot, and the slow tests pass again

First piece of v0.10 (Phase 18.2 "Upgrade testing", 18.6). Small change.

## Intent

From v0.10 on SaveSlot promises that later versions read earlier files. The other direction needs an
answer too: someone starts an older SaveSlot on files a newer one saved. Today their connections
seem to vanish and the local database is used without a check. With auto-update coming, trying an
older version gets more common. And the slow tests, which guard schema comparison, have to pass
before v0.10 builds on them. (Assumption: the owner did not state the reason; this is ours.)

## Today

| File | An older SaveSlot |
|---|---|
| `settings.toml`, `connections.toml`, `virtual.toml`, `diagrams.toml`, `workspaces.toml` | renames it to `.corrupt-<time>` and starts with defaults |
| `saveslot.db` | opens and writes it, no check |
| `.saveslot/` in a workspace | leaves it alone and says so (ADR-085): unchanged by this design |

## Behaviour

At start-up, before anything is read or written, SaveSlot checks the format of the six files above.
If any is newer than it knows, it changes nothing and shows only this window:

```
SaveSlot 0.10.0 can't open your files

A newer SaveSlot saved them. Nothing has been changed.

  settings.toml    needs SaveSlot 0.11.0 or newer
  saveslot.db      needs SaveSlot 0.11.0 or newer

Install that version to carry on.

                              [Open folder]  [Quit]
```

- Every newer file is listed, not only the first.
- There is no "start anyway".
- A damaged file is not a newer file. It is set aside and reported as today.
- If a newer SaveSlot saves a file while this one is running, this one neither renames nor
  overwrites it: saving fails with the same explanation.

### Naming the version

The files hold a format number, not a version, so an older SaveSlot cannot tell which release it
needs. From v0.10 each file also says so: `needs = "0.10.0"` beside `version`, and a `needs` row in
the `kv` table of `saveslot.db`. The value is the first release that reads that format; it changes
only when the format number does. Without it the window says "needs a newer SaveSlot".

### Tests

- **Upgrades from real files.** Small files as each tagged release (0.3 to 0.9) writes them are
  committed as fixtures. Each opens in the current version with its connections, settings, history
  and drafts intact. 0.1 and 0.2 have no tag; the database format before 0.3 is covered by running
  its migration alone.
- **PostgreSQL 15 views.** Before version 16, PostgreSQL writes the only table of a view in front
  of every column (`SELECT t2.id FROM t2`); later versions write `SELECT id`. Schema compare treats
  the two as equal when the view reads a single table, and stays strict otherwise.
- **The schema comparison test runs on every pull request** with its default 8 pairs per engine. It
  takes the first pairs of the same fixed sequence, and the PostgreSQL 15 failure is in the very
  first, so it would have been caught the same day. The 1,000 pairs stay weekly.

## Limits

- 0.9 and earlier cannot be changed: they still set a newer settings file aside.
- An older SaveSlot can still be tried beside a newer one with its own folders
  (`SAVESLOT_CONFIG_DIR`, `SAVESLOT_DATA_DIR`). The user docs say how.

## Not included

Backups before an upgrade, converting files back, and the separate folders of the Preview channel
(Phase 18.4).

## Approaches

1. **Stop and explain** (chosen by the owner). One check in one place; nothing can be lost. The older
   version cannot be used on those files.
2. **Start without them.** The older version opens, but with no connections, and every place that
   saves has to remember not to.
3. **Back up on upgrade.** Going back works, but changes made since are lost and the copies take disk
   space.

## Our calls

- The format is read on its own, before the rest of the file: a newer file may hold values this
  version cannot parse, and must not be mistaken for a damaged one.
- The database is opened read-only for the check. If it cannot be read, that is damage, not a newer
  format.
- View text is made equal in schema compare itself, not only in the test: a user comparing a
  version 15 server with a newer one meets the same false difference.

## Done when

- Each of the six files, made newer, stops start-up with every file on disk unchanged byte for byte.
- The upgrade fixtures pass on Linux, macOS and Windows.
- A weekly run is green on every PostgreSQL, CockroachDB, MySQL and MariaDB version, fuzzing
  included. It is started by hand once the branch is pushed.
- ADR-096, `docs/user/troubleshooting.md`, `docs/user/settings.md` and `CHANGELOG.md` are updated.

## Left to the builder

Where the check lives, the window's layout, how fixtures are produced from the old releases, and how
the first pairs are wired into `integration.yml`.
