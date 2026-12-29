# ADR-107: What stays stable from v0.10

- **Status:** Accepted (v0.10). Builds on ADR-096 (newer files), ADR-085 (workspaces), ADR-100 (keymaps) and ADR-105 (settings files).

## Context

People keep files that SaveSlot reads: settings, shortcuts, templates, a workspace in Git. They write names into them by hand. A later version that no longer knows a name breaks their work without a word. SaveSlot stays at 0.x, where anything may change, so what may not has to be said.

## Decision

1. **Later versions read every file v0.10 writes, with nothing lost:** `settings.toml`, `connections.toml`, `virtual.toml`, `diagrams.toml`, `workspaces.toml`, `keymap.toml`, `run.toml`, `tools.toml`, `code-style.toml`, `inspections.toml`, live templates, extractors, themes, an exported settings file, `.saveslot/` of a workspace, and `saveslot.db`. Files of 0.3 to 0.9 stay readable too.
2. **Names people write keep their meaning:** keys and values of these files, inspection names, the names of the shipped keymaps, and actions with their areas. An action that gets another name leaves an alias.
3. **Extractor templates:** each variable and helper in `docs/user/extractors.md` keeps its name, its arguments and its result.
4. **Command-line flags:** `--verbose` (`-v`) and `--perf` stay. `--force-panic` is for testing the crash report and is not promised.
5. **Adding is always allowed:** a new key, action, helper or flag. A change that an older version would misread raises the format number (ADR-096).
6. **An unknown database in a workspace** leaves out that one data source, by name. The others work and the file is not touched. The user's own `connections.toml` is different: there SaveSlot stops, because ADR-096 covers it.

What tests hold it to:

| Promise | Test |
|---|---|
| Files | An example of every kind, with every setting changed, in `saveslot-store/tests/fixtures/v0.10`; opened by `upgrades.rs` and `kept_files_tests.rs` |
| Actions | `keymap/kept_names.txt`: each name still works in its area |
| Templates | `template/promised.jinja` gives `promised.txt` |

The examples and the names are never edited to make a test pass. A release adds its own.

## Not promised

- The Rust crates, the layout of `saveslot.db`, log lines, and the wording and look of the app.
- That an older version reads the files of a newer one. It stops and says so (ADR-096).
- The default shortcuts. A change to one is in the changelog.

## Rejected

- **Promise it at a later version.** People already share workspaces and templates.
- **Write the examples in the test.** Code that writes and reads them changes together, so the test would pass while old files break.

## Consequences

- A name chosen badly stays, or gets an alias for good.
- Writing the examples found two faults in extractor templates, now fixed: `quote_ident` used double quotes on MySQL and MariaDB, and `csv_escape` did not accept `delimiter` by name.
