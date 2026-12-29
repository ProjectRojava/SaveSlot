# ADR-105: The settings archive is one readable file, and an import only adds and updates

- **Status:** Accepted (v0.10). Builds on ADR-085 (what a shared file may not say), ADR-096 (newer files), ADR-102 (importing connections) and ADR-104 (external tools).

## Context

A setup is spread over many files in the config folder, and connections point at passwords in the keychain. People want it on another computer, or want to give it to a colleague (CU-6). The file may come from anybody. An import must not lose a connection, send a saved password to another server, or start a program that nobody looked at.

## Decision

1. **One TOML file** with `version`, `needs`, `made_by`, `[settings]`, `[files]`, `[[tool]]`, `[[connection]]` and `[[folder]]`. These names are frozen with v0.10. Files that people write by hand are in it as text. Settings that are the default, the folders of client programs and the old `[keybindings]` are not.
2. **`version` goes up** when this form changes so that an older SaveSlot would read it wrongly, and also when a form inside it does: a connection, a tool or an embedded file. An archive that is too new is refused as a whole, with the version it needs. What is only unknown is named and left out.
3. **No secrets, or no file.** The whole archive is checked before anything is written, also inside the texts. A find stops the export and names the place, never the value. A key in a web address counts (`?apikey=…`), so an own map server with one stops the export of the settings. Names that sound like a secret count only in settings, tools and connections: a shortcut for a command called `…Token…` is no secret.
4. **An import merges.** The user ticks sections. Entries are added and updated, never removed.
5. **An id counts only with its target.** SaveSlot keeps a password under the connection's id. An id from the archive is used only if the connection here with that id has the same engine, server, port, database, user and proxy (or path). Else a connection with the same target is updated, or a new one with a new id is made, which asks for its password.
6. **A connection never becomes less careful.** An update changes name, folder, colour, time limits and shown schemas. TLS, certificates, sign-in, options and scripts stay as they are here. The production tag, its own or its folder's, and read-only are never removed. Another tag stays, with the folder, if the user's rules for risky statements ask for more with it than with the new one.
7. **Some things are looked at first.** Tools, passwords from a command or file, startup scripts, `SET` lines, options, client certificates, guard rules that allow more, and a map server each have a tick of their own, which starts empty. They are shown whole. A new connection that goes through a proxy says which one beside its address. The list of such parts of a connection is the one workspaces use (`saveslot-core::careful`).
8. **File names are checked, links are left alone.** A name must be plain, with the right ending, and one that every system accepts. Names that differ only in capitals are one file.
9. **All or none.** On **Import** the files are read again. If one changed since the preview, the new preview is shown. Each file that will change is first copied to `before-import/<date and time>/`, of which five are kept. If a write fails, the others are put back.
10. **That last step runs on the UI thread,** as saving settings does. Nothing else in SaveSlot can then save old settings in between.

## Rejected

- **Replacing sections.** A true copy, but it deletes connections that are already there.
- **A tick for every entry.** Full control, with a long list each time.
- **A zip of the files.** It cannot be read or compared at a glance, and the check would have to unpack it.
- **Leaving out what looks like a secret and exporting the rest.** The user would find out on the new computer.
- **Passwords in the archive, encrypted.** SaveSlot would have to be trusted with a second place for them.
- **Trusting an archive made on the same computer.** SaveSlot cannot tell.

## Consequences

- What was removed on one computer stays on the other.
- The check can be wrong. The user can take a section out of the export.
- A keymap is merged command by command, so comments in the exported `keymap.toml` do not come along, and entries for other systems are named and left out.
- Every change to `connections.toml`, `tools.toml` or an embedded file needs a look at the archive's `version`.
- The archive names servers, users and paths. The export dialog says so.
