# Phase 16e: Grid, editing and transactions

| | |
|---|---|
| **Parent** | [Phase 16](phase-16-mysql-mariadb.md) §16.2 |
| **Depends on** | 16d (describe, row identity) |
| **Unblocks** | 16i |
| **Size** | L |

## Goal

Browsing, filtering, sorting and editing a MySQL or MariaDB table works with the same guarantees as on PostgreSQL: buffered edits, the exact SQL in review, one transaction, optimistic checks, and a generated key shown after insert. Transactions behave as the user expects, including the statements that commit on their own.

## Work

- [ ] **Paging and filters** through the existing planner with the MySQL dialect: `LIMIT n+1`, keyset paging where the identity allows it, `IS NOT DISTINCT FROM` written as `<=>`, collation-aware sort labels.
- [ ] **Apply** (plans from `saveslot-core::edit`):
  - Parameters `?` with a cast per S23 so values travel as text; identifiers through the dialect's `quote_ident`.
  - Optimistic checks on every edited column and the identity with `<=>`, **comparing as `BINARY`**: verified on MySQL 8.4 and MariaDB 11.8 that `CAST(x AS CHAR)` equals `'ABC'` to `'abc'` and `'a'` to `'a '`, which would hide a concurrent edit, while `CAST(x AS BINARY)` compares exactly (a test changes only the case, and only a trailing space, of a value); a row-count mismatch is a conflict. MySQL reports *matched* or *changed* rows depending on `CLIENT_FOUND_ROWS`: the driver sets the flag so the count means matched rows, and a test proves it.
  - Inserts: no `RETURNING` on MySQL, so the new row is re-selected by identity; `LAST_INSERT_ID()` supplies an auto-increment key. MariaDB 10.5+ uses `INSERT … RETURNING` (`Capabilities::RETURNING`).
  - Retry only on deadlock and lock-wait errors that MySQL classes as retryable (`40001`, error 1213), bounded with backoff; never after a lost connection at `COMMIT`.
- [ ] **Transactions:** autocommit, Manual and Smart modes; isolation levels and savepoints by capability.
- [ ] **Implicit commit** (ADR-083 capability): a DDL or other auto-committing statement in Manual or Smart mode with an open transaction asks first: "this statement commits the open transaction". The classification is pure, in `saveslot-core::guard`, from the statement kind.
- [ ] **Value editors** for `ENUM`, `SET`, `BIT`, `YEAR`, `JSON`, spatial and zero dates, using the existing editor kinds where they fit.

## Tests

- Unit: generated SQL per dialect (snapshots), implicit-commit classification, conflict detection with matched-rows counts.
- Integration on MySQL and MariaDB: insert into an auto-increment table shows the generated id; a concurrent change is a conflict and nothing is applied; a deadlock is retried and succeeds; read-only profiles refuse before `BEGIN`.
- UI: the implicit-commit warning appears in Manual mode with an open transaction and not in autocommit.

## Acceptance

Parent criterion 3: editing a table with an auto-increment primary key shows the generated id after insert on both engines.

## Docs

`docs/user/editing-data.md` and `docs/user/transactions.md`: MySQL notes; `docs/user/mysql-mariadb.md`: implicit commits.
