# Phase 15p: Roles, grants and default privileges

| | |
|---|---|
| **Parent** | [Phase 15](phase-15-insight.md) §15.9 |
| **Depends on** | 15n (ADR, capabilities); Phase 14 (grants in the generators, runner, role stub) |
| **Unblocks** | — |
| **Size** | L |

> **Status:** role form (attributes, memberships, masked password), grants matrix with column privileges, and schema default privileges are built. Not yet: membership graph, per-dialect role DDL snapshots, effective-privileges picker in the dialog.

## Goal

See who can do what, change privileges in a matrix with the exact `GRANT`/`REVOKE` shown first, and create or change roles, passwords included, without a password ever appearing anywhere (AD-1, AD-2).

## Work

- [ ] **ADR (next free number): role passwords.** The password is never shown, logged, written to history or kept after the dialog closes. Where the engine accepts a pre-hashed verifier (PostgreSQL SCRAM-SHA-256; CockroachDB if S31 confirms), SaveSlot computes it locally and sends that, so the plain password never reaches the server's logs either. The preview shows `PASSWORD '***'`: the one place where the preview is not byte-for-byte what runs, and the ADR says so. Where the hashing code lives, and any dependency it needs.
- [ ] **Roles** (AD-1), where `Capabilities::ROLES` is set:
  - A **Roles** node per data source: roles with their attributes (login, superuser, create role or database, replication, bypass RLS, connection limit, valid until).
  - Memberships as a graph of `GRANT role TO role` (members and member of, with admin option and inheritance).
  - **Effective privileges** of a role on a chosen object, through memberships (PostgreSQL `has_*_privilege`; CockroachDB `SHOW GRANTS … FOR`).
- [ ] **Default privileges:** model, introspection on PostgreSQL and CockroachDB, diff and DDL (`ALTER DEFAULT PRIVILEGES [FOR ROLE] [IN SCHEMA] GRANT|REVOKE`), with a `MODEL_VERSION` bump if the cached model changes.
- [ ] **Grants editor** (AD-2):
  - For an object or a schema: roles × privileges (columns per kind: `SELECT`, `INSERT`, `UPDATE`, `DELETE`, `TRUNCATE`, `REFERENCES`, `TRIGGER`, `USAGE`, `EXECUTE`, …), with grant option; column privileges for tables.
  - A default privileges tab for a schema or role.
  - Edits produce `GRANT`/`REVOKE` through the Phase 14 generator and diff; the preview updates live; Execute runs through the runner; Copy SQL and Open in console as in every Phase 14 dialog.
- [ ] **Role dialog finished:** replaces the 14k stub. Attributes, password (per the ADR), memberships, valid until, and for an existing role its grants; create and alter.

## Tests

- Snapshot: DDL for roles, memberships, grants and default privileges, per dialect.
- Unit: password masking: no generated text that leaves the dialog contains the password; the verifier is computed correctly (known vectors).
- Integration on PostgreSQL and CockroachDB: grant and revoke round trip (introspection afterwards shows exactly the change), default privileges apply to a table created afterwards, a role created with a password can log in.
- UI: previewed text equals executed text apart from the masked password; read-only profiles refuse; production profiles confirm; the password is not in history or test output.

## Acceptance

Parent criterion 7: granting and revoking through the grants editor, including default privileges, runs exactly the previewed SQL, and introspection afterwards shows the change. No role password appears in a preview, history, log or test output.

## Docs

`docs/user/administration.md`: roles, memberships, effective privileges, the grants editor, default privileges, and how passwords are handled.

## Status

Done: ADR-076 (passwords), SCRAM verifier and `set_role_password`, Roles list with memberships, default privileges read and `ALTER DEFAULT PRIVILEGES` diff, effective table privileges read, integration tests. Not done: the grants editor, the default privileges tab, the finished role dialog and its UI tests, membership graph, role DDL snapshots per dialect.
