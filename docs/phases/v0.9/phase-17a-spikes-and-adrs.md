# Phase 17a: Spikes and decisions

| | |
|---|---|
| **Parent** | [Phase 17](phase-17-workspace.md) §17.1 |
| **Depends on** | Phase 15 |
| **Unblocks** | 17b (ADR-085), 17e (S24), 17l (S25) |
| **Size** | M |

## Goal

Settle what a workspace is on disk and in code, whether `gix` can drive read-only Git fast enough without shelling out, and whether the PL/pgSQL debugger goes ahead in v0.9. No product code ships here.

## Work

- [ ] **ADR-085: workspaces.**
  - **Name.** In code, "workspace" already means the main window (`saveslot-app::workspace`, key context `Workspace`). The ADR decides the domain word and the code names so the two never collide (for example the window module and key context renamed, or the new concept named differently in code while the UI says "workspace"), and adds the word to `CONTEXT.md` and CLAUDE.md's vocabulary.
  - **Layout:** `.saveslot/workspace.toml` (format version, data sources, file and folder mappings, layout reference), `.saveslot/virtual.toml` (Phase 14 virtual keys moved or referenced), `.saveslot/run.toml`, `.saveslot/code-style.toml`, `.saveslot/inspections.toml`, `.saveslot/templates/`, `.saveslot/extractors/`; `.saveslot/local/` for per-user state that is never committed, with an auto-generated `.gitignore`.
  - **Versioning and migration** like `settings.toml`: versioned, atomically written, an unreadable file moved aside, never silently overwritten; unknown keys kept on rewrite so a newer SaveSlot's file survives an older one.
  - **Secrets:** a check on every write to `.saveslot/` that refuses passwords, tokens and credentialed URLs (roadmap §8), with the file and key named. Workspace data source secrets live in the keychain keyed by workspace id and data source id.
  - **Scopes:** the workspace is a new layer appended to `saveslot-lang::layers` (ADR-073, CU-7), after the user's config folder; callers do not change.
  - **Consoles and files:** how an open `.sql` file differs from a console draft (saved to disk on save, not to `saveslot.db`; drafts stay as today when no workspace is open), and what "no workspace" mode keeps.
  - **Where code lives:** workspace format, secret check and mapping resolution pure in `saveslot-core` or `saveslot-store`; file watching and the index off the UI thread in the store; the new dependencies (`notify`, `gix`) named with their pinned versions.
- [ ] **Spike S24: `gix`.** Read-only status (index vs worktree vs HEAD), the blob at HEAD for a path (for diffs), ignore rules, the current branch name; time for status on a 10k-file repository, cold and warm, with the budget the ADR then sets; no `git` process. Records the feature set and pinned version, or the fallback if it fails.
- [ ] **Spike S25 (stretch): `pldbgapi`.** Not run in v0.9; moved to v0.10 with [17l](../v0.10/phase-17l-plpgsql-debugger.md). Drive a PL/pgSQL debug session through the extension's functions with a target session and a proxy session: breakpoints, step over/into/out, continue, variables, stack, abort. Which PostgreSQL versions and managed services ship the extension. A go/no-go for 17l in v0.9, recorded in `docs/decisions/spikes.md`.

## Tests

- S24: a timing test on a generated 10k-file repository, kept as a benchmark.
- S25: the spike's script against the test server with the extension installed, if go.

## Acceptance

ADR-085 accepted by the owner; S24 and S25 recorded with a decision each.

## Docs

ADR-085, `docs/decisions/spikes.md` (S24, S25), `CONTEXT.md` (workspace vocabulary).
