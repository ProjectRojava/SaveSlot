# ADR-073: Inspections

- **Status:** Accepted (Phases 15a to 15d).

## Decision

1. **Inspections are pure and live in `saveslot-lang`**, beside the Phase 11 diagnostics, and run on the same background pass over the same `Analysis`. Each one is a value of the `Inspection` trait: a stable kebab-case `id`, a `title`, a `description`, a `default_severity`, `applies_to(dialect)`, `check(&Analysis, &StatementAnalysis, &InspectContext, &mut Vec<Finding>)`, and the fixtures that prove it (`positives`, `negatives`). A registry lists them; `docs/user/inspections.md` is generated from the registry, and a test fails when the committed page differs.
2. **A finding** has a byte range, a message, a severity and the ids of the fixes that apply (`FixId`). The id of the inspection travels with it.
3. **Severity** has three levels: error, warning, weak warning. The editor shows weak warnings as hints. The production tag raises exactly one inspection, `delete-without-where` (`UPDATE` and `DELETE` without a `WHERE` or with an always-true one), from warning to error; it is the same condition the guard rails (Phase 11f) block on, and the inspection never replaces them.
4. **Never noisy.** An inspection reports nothing next to a syntax error, and nothing on a name or type the model could not decide (`Resolved::Unknown`, `Ty::Unknown`). Version-dependent inspections report nothing when the server version is unknown. Every inspection has at least five positive and five negative fixtures, and a generated gate set (hundreds of realistic statements against the shop model, each finding annotated) fails on any finding that is not annotated, before an inspection is on by default.
5. **Profiles** are `inspections.toml` in the config folder: `[inspections]` maps an id to `"error"`, `"warning"`, `"weak-warning"` or `"off"`. An unknown id or value is reported in the messages and ignored; the rest still applies.
6. **Suppression:** `-- saveslot:ignore <id>[, <id>]` in a line comment directly before a statement (blank lines allowed between, nothing else) silences those inspections for that statement; `-- saveslot:ignore-file <id>` anywhere silences them for the whole text. A suppression that silences nothing is itself reported as a weak warning (`unused-suppression`). The ids `*` and `all` are not accepted: a suppression names what it hides.
7. **Fixes** are pure functions of the analysis and a finding returning `TextEdit`s, or a request the app carries out (opening the table dialog with a name filled in). They live in `saveslot-lang` and are listed by id in the finding; applying one is one undo step.
8. **Scope loader (CU-7):** a setting file is read through an ordered list of layers, each layer overriding the ones before it per key. v0.8 has one layer, the user's config folder; Phase 17 appends the workspace layer, and no caller changes. The loader is generic over the file kind: inspection profiles use it from 15b; code style, templates and extractors from 15i. No workspace code ships in v0.8.
9. **`FileContext`** carries the server version (major, minor) and whether the connection is tagged production, so inspections stay pure.

## Consequences

Findings are only as good as the model that is loaded; a console on a database whose columns are not loaded yet gets fewer findings, never wrong ones. A suppression comment is text in the user's script, so it travels with the file. Turning an inspection off is a user-level setting until Phase 17.
