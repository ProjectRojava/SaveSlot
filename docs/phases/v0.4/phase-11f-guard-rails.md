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

- [ ] Run pipeline: classify every statement before execution, whether run from the editor, a script or a console.
- [ ] Confirmation dialog for `Write { bounded: false }`, `Ddl`, `TRUNCATE`, `DROP` and `Unknown` on production-tagged profiles: statement text, data source name and colour, **Run** / **Cancel**.
- [ ] Optional **Run in transaction and roll back** (dry run): executes inside `BEGIN … ROLLBACK`, shows affected row counts, leaves data unchanged. Must respect `cancel_until_idle` and never leave a transaction open.
- [ ] Rule set per environment tag in settings: each class is `allow | confirm | block`. Defaults: production confirms the classes above; others allow.
- [ ] Read-only profiles: block `Write`, `Ddl`, `Unknown` and `Session` statements that change state, at the session before `BEGIN`, with a clear message.
- [ ] After DDL, targets from classification drive precise model invalidation, replacing Phase 10's whole-database fallback.
- [ ] ADR for the safety trade-offs (Unknown = write, function calls not analysed, the dry-run caveats such as sequences and non-transactional side effects).
- [ ] User doc `docs/user/guard-rails.md`.

## Tests

- Unit: rule evaluation matrix (class × tag × rule).
- Integration on PG, CRDB and SQLite: `DELETE FROM t` confirms, `DELETE FROM t WHERE id = 1` does not; dry run reports row count and the data is unchanged; read-only profile refuses before `BEGIN`.
- UI: dialog flow (confirm, cancel, dry run).

## Acceptance

Acceptance criterion 6 of the parent phase passes on PG and CRDB; SQLite where applicable.
