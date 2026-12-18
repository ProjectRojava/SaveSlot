# Phase 15b: Inspection framework

| | |
|---|---|
| **Parent** | [Phase 15](phase-15-insight.md) §15.2 |
| **Depends on** | 15a (ADR-073) |
| **Unblocks** | 15c, 15d, 15e, 15f, 15i |
| **Size** | L |

## Goal

Inspections run in the editor with the same speed and resilience as today's diagnostics, users can turn each one up, down or off, and nothing noisy ships: every inspection is held to a gate set before it is on by default. The first two inspections prove the path end to end.

## Work

- [ ] **Framework** in `saveslot-lang` (ADR-073): the `Inspection` trait, a registry, findings, and running them in the existing analysis pass after the Phase 11 diagnostics. Inspections never report next to a syntax error, and never on a name the model could not decide (`Resolved::Unknown`), as today.
- [ ] **Context:** `FileContext` gains the server version and the profile's tag (production or not). The query tab fills them from the session.
- [ ] **Profiles:**
  - `inspections.toml` in the config folder: severity and on/off per id.
  - The scope loader from ADR-073, used here first; it has the user scope only.
  - A settings page lists inspections by group with their description, default and current severity, and a reset.
- [ ] **Suppression:** `-- saveslot:ignore <id>` for the next statement and `-- saveslot:ignore-file <id>`; an unused suppression is reported.
- [ ] **First inspections:**
  - `UPDATE`/`DELETE` without `WHERE`, or with one that is always true (`1 = 1`, `true`): a warning, an error on production profiles. It agrees with the guard rails (Phase 11f); it does not replace them.
  - `= NULL` / `<> NULL`.
- [ ] **Problems:** the console's Problems tab groups by inspection and severity, shows the id, and navigates. Findings show as editor underlines with their message and id.
- [ ] **Docs generation:** `docs/user/inspections.md` is generated from the registry (id, title, description, default severity, engines, an example). A test fails when the committed page differs.
- [ ] **Gate set:** ≥ 500 statements generated from templates over the test model (`inspect/gate.rs` in `saveslot-lang`), each with the findings it must produce written next to its template. The test fails on any unannotated finding and on any expected one that is missing. (Generated in memory rather than as files under `fixtures/`: a template change is one line, not a hundred files.)

## Tests

- Snapshot: each inspection with at least five positive and five negative `$0` fixtures.
- Unit: profile parsing and merging by scope (unknown ids, bad severities); suppression, including an unused one; the production tag raising severity.
- The gate set and the corpus test (Phase 11m) with inspections on: no panic, no unannotated finding.
- Perf gate: inspections on the 10k-table fixture stay within the Phase 11 analysis budget.
- UI: a finding appears in Problems with its group, and turning the inspection off removes it.

## Acceptance

1. An `UPDATE` without `WHERE` is underlined in a console, as an error on a production profile; turning the inspection off in settings removes it.
2. The gate set passes with both inspections on.
3. `docs/user/inspections.md` is generated and checked by a test.

## Docs

`docs/user/inspections.md` (generated) and a section in `docs/user/sql-editor.md`: what inspections are, profiles, suppression comments, the Problems tab.
