# Phase 11f: Guard rails and read-only second layer

| | |
|---|---|
| **Parent** | [Phase 11](phase-11-language-engine.md) §11.6 |
| **Depends on** | 11e (classification); can ship before the IDE features |
| **Unblocks** | none; safety-critical, so schedule early |
| **Size** | M |

## Goal

On production-tagged profiles, risky statements ask first. Read-only profiles block writes by classification before the server sees them (the server remains the first layer).

## Work

- [x] Run pipeline: classify every statement before execution, whether run from the editor, a script or a console.
- [x] Confirmation dialog for `Write { bounded: false }`, `Ddl`, `TRUNCATE`, `DROP` and `Unknown` on production-tagged profiles: statement text, data source name and colour, **Run** / **Cancel**.
- [x] Optional **Run in transaction and roll back** (dry run): executes inside `BEGIN … ROLLBACK`, shows affected row counts, leaves data unchanged. Must respect `cancel_until_idle` and never leave a transaction open.
- [x] Rule set per environment tag in settings: each class is `allow | confirm | block`. Defaults: production confirms the classes above; others allow.
- [x] Read-only profiles: block `Write`, `Ddl`, `Unknown` and `Session` statements that change state, at the session before `BEGIN`, with a clear message.
- [x] After DDL, targets from classification drive precise model invalidation, replacing Phase 10's whole-database fallback.
- [x] ADR for the safety trade-offs (Unknown = write, function calls not analysed, the dry-run caveats such as sequences and non-transactional side effects).
- [x] User doc `docs/user/guard-rails.md`.

## Tests

- Unit: rule evaluation matrix (class × tag × rule).
- Integration on PG, CRDB and SQLite: `DELETE FROM t` confirms, `DELETE FROM t WHERE id = 1` does not; dry run reports row count and the data is unchanged; read-only profile refuses before `BEGIN`.
- UI: dialog flow (confirm, cancel, dry run).

## Acceptance

Acceptance criterion 6 of the parent phase passes on PG and CRDB; SQLite where applicable.

## Implementation notes

Decisions are in [ADR-026](../../decisions/ADR-026-guard-rails.md); the user page is `docs/user/guard-rails.md`.

- Rules and decisions: `saveslot-core::guard` (`GuardClass`, `GuardAction`, `GuardRules`, overrides from the `[guard]` table of `settings.toml`); classification and read-only verdicts: `saveslot-lang::guard`; the gate, dry run and dialog: `QueryTab` and `guard_dialog.rs`.
- Differences from the plan: the read-only check runs in the app's run pipeline (before `BEGIN`) rather than inside the driver session, so `saveslot-pg` does not depend on the language crate; the server's own read-only setting stays on underneath. Rules are edited in `settings.toml`, not in the Settings window. `Write { bounded: false }` and `TRUNCATE` / `DROP` are separate guard classes so they can have separate rules.
- Verified: unit matrices (rules, classification, read-only verdicts, DDL schemas), fake-session UI tests of the gate, dry run and DDL events, and an end-to-end flow on a real SQLite file. The PostgreSQL and CockroachDB flow is written (`the_guard_rails_work_on_postgres_and_cockroachdb`) but was skipped here: no `SAVESLOT_TEST_*` variables were set. The dialog was exercised through the query tab's methods that its buttons call; it has not been seen in a real window.
