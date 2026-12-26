# ADR-096: An older SaveSlot stops when a newer one saved its files

- **Status:** Accepted (v0.10). `keymap.toml` (ADR-100) and the `run.toml` of this computer (ADR-101) follow it too.

## Context

From v0.10 on, later versions read the files of earlier ones. The other direction had no good answer. An older SaveSlot renamed a newer `settings.toml` or `connections.toml` to `.corrupt-<time>` and started with defaults, so connections seemed to vanish. It opened a newer `saveslot.db` and wrote to it without a check.

The files hold a format number, not a version, so an older SaveSlot could not even say which release its user needs.

## Decision

1. **Stop and explain.** Before anything is read or written, the log included, SaveSlot checks the format of `settings.toml`, `connections.toml`, `virtual.toml`, `diagrams.toml`, `workspaces.toml` and `saveslot.db`. If any is newer than it knows, it changes nothing and shows one window that lists them, with **Open folder** and **Quit**. There is no "start anyway".
2. **The format is read on its own.** A newer file may hold values this version cannot parse. That must not make it look damaged. A file that is damaged is still set aside and reported, as before.
3. **`needs`** stands beside `version` in each file, and in the `kv` table of `saveslot.db`: the first release that reads that format. It changes only when the format number does. Without it, or if it does not look like a version, the window says "needs a newer SaveSlot".
4. **While running, too.** If a newer SaveSlot saves a file while this one is open, this one neither renames nor overwrites it. Saving fails and says why. `LocalDb` checks the format before each use. The text of consoles and unsaved files can then no longer be kept for the next start, so SaveSlot shows a lasting notice, and asks before it quits or disconnects.
5. **The check leaves no trace.** SQLite creates `-wal` and `-shm` files next to a database even to read it. When there is no write-ahead log, the format number is read from the file's header and the rest through an immutable connection, which creates nothing.

`.saveslot/` in a workspace is not part of this: it already leaves newer files alone (ADR-085), and it does not get `needs`.

## Rejected

- **Start without the newer files.** The older version opens, but with no connections, and every place that saves has to remember not to.
- **Back up on upgrade, and go back to the backup.** Changes made since are lost without a word, and the copies take disk space.

## Consequences

- An older version cannot be used on the files of a newer one. It can be tried beside it with folders of its own (`SAVESLOT_CONFIG_DIR`, `SAVESLOT_DATA_DIR`).
- 0.9 and earlier cannot be changed: they still set newer TOML files aside, and open a newer database unchecked.
- Whoever raises a format number also sets its `needs` to the release it ships in. Both stand in one constant (`Format`), and for the database next to the migrations.
