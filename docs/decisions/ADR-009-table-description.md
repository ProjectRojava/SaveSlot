# ADR-009: Table description, row identity and DDL (Phase 5)

- **Status:** Accepted. `TableDescription` is the **input contract of Phase 6 (editing)**.

## The contract (`saveslot-core::describe`)

`SessionHandle::describe_table(database, schema, table) -> TableDescription` returns: kind, comment, columns (`ColumnDef`: type via `format_type`, nullability, default,
`Generated::{None, Stored, Virtual, IdentityAlways, IdentityByDefault}`, hidden flag for CockroachDB's `rowid`, comment, non-default collation), primary key,
unique constraints, outgoing foreign keys, incoming foreign keys (`referenced_by`), checks, indexes (key columns/expressions, `INCLUDE`/`STORING`, predicate, method, size),
partition info (PostgreSQL) and view definition, plus `row_identity`.

**Phase 6 rules built on it**
- Edit a row only when `row_identity.is_editable()`; identify rows with `row_identity.columns()`. `PrimaryKey(["rowid"])` on CockroachDB is a *hidden* key:
  select it for identity but do not show it unless "show hidden" is on.
- Generated (`Stored`/`Virtual`) and `IdentityAlways` columns are not writable; `IdentityByDefault` and columns with a `default` may be omitted on insert.
- Use `type_name` (a `format_type` string) for the cast in `$n::text::<type>` parameters.

## Row identity (pure, unit-tested)

Primary key first; otherwise the unique **constraint** (never a plain unique index) with the fewest columns whose columns are all `NOT NULL`; views, materialized views and
foreign tables are read-only with a reason. CockroachDB tables without a declared key report the hidden `rowid` as the primary key (taken from the primary index, since
`pg_constraint` has no row for it). The result also feeds the sidebar lock badge (`RelationInfo.has_row_identity`, set when a table is described).

## Queries

Six small catalog queries per table (`describe_relation`, `_columns`, `_constraints`, `_indexes`, `_children`, `view_definition`) with CockroachDB overrides where its catalogs differ
(`attishidden`, no partition metadata, no index sizes: it reports `0`). They compose well on both servers (`pg_get_constraintdef`, `pg_get_indexdef`, `format_type`,
`unnest … with ordinality`), PostgreSQL 18's `NOT NULL` constraint rows (`contype 'n'`) are ignored (nullability comes from `attnotnull`).
**CockroachDB speed:** its virtual catalog tables are slow when filtered by *name*; resolving the relation once to an oid (`(quote_ident($1)||'.'||quote_ident($2))::regclass::oid`) and filtering on
that, and looking the primary key up once instead of per column, took `describe_table` of a 50-column table from ~200 ms to ~130 ms (PostgreSQL: ~7 ms). The target is < 150 ms, so the margin is thin.
Index key columns, `INCLUDE`/`STORING` and predicates are parsed from the server's `CREATE INDEX` text rather than reconstructed from `indkey`.

## DDL

- **CockroachDB:** `SHOW CREATE <relation>`, verbatim.
- **PostgreSQL:** reconstructed by the pure `format_pg_ddl`: columns (type, collation, default / generated / identity, `NOT NULL`), inline named constraints from `pg_get_constraintdef`,
  `PARTITION BY` / `PARTITION OF`, `CREATE INDEX` for indexes that do not back a constraint, `COMMENT ON`, and a header listing what is omitted (triggers, policies, grants,
  storage parameters, ownership). Views use `pg_get_viewdef`.
- **Round-trip test** (`tests/describe.rs`): every fixture table's DDL is executed into a scratch schema, described again and compared field by field with the original (this is the main correctness check).

## Golden files

`tests/golden/{pg,crdb}/describe/*.json` pin the description of each fixture table. Each file records the server **major version** it was generated on and is skipped (with a message) on other majors,
because constraint/default text differs slightly between PostgreSQL releases. Regenerate with `UPDATE_GOLDEN=1`.

## UI

Structure view: a plain flex layout (not `DataTable`) with collapsible sections (columns, keys & constraints, foreign keys both ways, indexes, partitions) and an editability banner; foreign key
targets are clickable and open or focus that table. DDL view: a read-only `Editor` with Copy and "Open in new query tab". The description loads as soon as a table tab opens (a few ms) so the sidebar lock appears.

## Not done / limits

- Triggers, RLS policies and grants are not described (the PostgreSQL DDL header says so). Exclusion constraints and deferrable options appear only as far as `pg_get_constraintdef` prints them.
- CockroachDB partitions (zone-config based) are not described.
- Materialized views get their definition and indexes; per-column comments on views are not reconstructed.
- Not looked at in a real window (no screenshot facility here); the layout is exercised headlessly only.
