# ADR-061: Changing types, domains and partitions

- **Status:** Accepted (Phase 14h).

## Context

Most changes to a user type cannot be made in place: an enum cannot lose or reorder values, a domain cannot change its base type and a range type cannot be altered at all. `DROP TYPE … CASCADE` would "work" by dropping the columns that use the type, with their data. Probed against PostgreSQL 18 and CockroachDB v26.4:

| | PostgreSQL | CockroachDB |
|---|---|---|
| `ALTER TYPE … ADD VALUE [BEFORE]` | yes, usable only after commit | yes |
| `ALTER TYPE … ADD / ALTER / DROP ATTRIBUTE` | yes, not while a column uses the type | not implemented |
| Domains | yes | yes, including `ALTER DOMAIN` |
| Range types | yes | not implemented |
| Partitions in `pg_catalog` | yes | a partitioned table looks like any other |
| Extensions in `pg_extension` | yes | not listed |

## Decision

1. **In place where the server can:** new enum values, composite attributes (PostgreSQL, when what stays keeps its order), domain default, not-null and checks, `ALTER EXTENSION … UPDATE`.
2. **Otherwise replace, never `CASCADE`:** rename the old type, create the new one, convert each column that keeps the type with `USING column::text::new` (dropping and restoring its default), drop the old type last. The change is marked destructive. A value the new type lacks fails the conversion; PostgreSQL then rolls everything back.
3. **Refuse before the first statement** what would fail half-way: a type another type is made of, and composite or range types that columns use.
4. **A new enum value that a later statement names runs on its own**, outside the transaction, as both servers require. It stays even if the rest fails. Other additions stay in the transaction.
5. **A partition compares only what is its own** while it stays in place. Moving it is `DETACH` / `ATTACH`; attaching leaves the parent's constraints and indexes to the server.
6. **CockroachDB partitioning and extensions are not modelled**, so they are not compared or written. Range types are refused.
7. **Extensions and tablespaces stay out of the random generator:** extensions are per database and the test servers are shared; tablespaces need a superuser and a directory.

## Consequences

- CockroachDB runs each statement by itself (ADR-059), so a failed conversion there leaves the renamed type behind with the columns not yet converted. Nothing is lost, but it has to be finished by hand.
- A check constraint or partial index that compares a replaced enum with a literal can make the conversion fail.
- A range type's operator classes and support functions are not read, so a replaced range keeps only its subtype.
- A CockroachDB materialized view cannot be both empty (`WITH NO DATA`) and indexed.
- CockroachDB v26.4 fails a lookup of view rules (`pg_rewrite` joined by oid) with "materialized view … is being added" while any materialized view in the database is being built. The dependency query casts its join columns to force a scan instead.
