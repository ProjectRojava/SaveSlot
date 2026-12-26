# Phase 17k: External tools and settings export

| | |
|---|---|
| **Milestone** | v0.10.0 (moved from v0.9, not started there) |
| **Parent** | [Phase 17](../v0.9/phase-17-workspace.md) §17.8 |
| **Depends on** | — (17b for `$FILE` placeholders on workspace files) |
| **Unblocks** | — |
| **Size** | M |

**Design:** [External tools and the settings archive](../../superpowers/specs/2026-12-26-external-tools-and-settings-archive-design.md) · **Plan:** [build plan](../../superpowers/plans/2026-12-26-external-tools-and-settings-archive.md) · **Decisions:** [ADR-104](../../decisions/ADR-104-external-tools.md), [ADR-105](../../decisions/ADR-105-settings-archive.md)

## Goal

Run the user's own tools on the current file or data source, and move a whole SaveSlot setup to another machine in one file (CU-5, CU-6). Per the parent's risks, this subphase may move to a later milestone. If it ships in v0.10, the settings archive is one of the formats Phase 18.6 freezes.

## Work

- [ ] **External tools:** name, program, arguments with placeholders (`$FILE`, `$FILE_DIR`, `$SELECTION`, `$DATASOURCE_HOST`, `$DATASOURCE_PORT`, `$DATASOURCE_DB`, `$DATASOURCE_USER`; never the password, and no placeholder can reach it), working folder, output to Background Tasks or a new console. Runnable from Find Action. Arguments are passed as a list, never through a shell; a placeholder with no value refuses the run with its name.
- [ ] **Settings export:** one TOML archive of settings, keymap, code style, inspections, templates, extractors, user themes and global data sources without secrets; the secret check runs on the archive before it is written.
- [ ] **Settings import:** shows what each section adds and changes and lets the user choose sections; it never deletes. Programs, scripts and password sources have ticks of their own, which start empty. Imported data sources ask for passwords on first connect; nothing is applied until confirmed.

## Tests

- Unit: placeholder expansion (missing values, quoting, UTF-8), archive round trip, secret check on export.
- Integration: an external tool runs with the expected arguments and its output reaches Background Tasks.
- UI: settings import diff, partial import.

## Acceptance

An external tool runs from Find Action with the current file and data source; a settings archive exported on one machine imports section by section on another with no secrets in the file.

## Docs

`docs/user/customization.md`: external tools, settings export and import.
