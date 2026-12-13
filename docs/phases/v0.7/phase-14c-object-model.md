# Phase 14c: Object model for diff and DDL

| | |
|---|---|
| **Parent** | [Phase 14](phase-14-schema-tooling.md) §14.3 |
| **Depends on** | 14a (ADR-058, ADR-059) |
| **Unblocks** | 14d, 14e |
| **Size** | L |

## Goal

The model holds everything needed to compare and recreate the core kinds (schemas, tables, columns, constraints, indexes, sequences and views) on PostgreSQL, CockroachDB and SQLite.

Today it holds what browsing needs. Sequences are `Generic` bodies (attributes and source text), `Column.generated` is a short text, and constraints and indexes keep the engine's own definition text. None of that can be compared field by field or turned back into DDL. 14h and 14i do the same for the other kinds.

## Work

- [ ] **Identity.** An object key that does not depend on OIDs (ADR-058), and lookup by key in `ModelIndex`.
- [ ] **Columns:** identity (always or by default, with its sequence options), generated columns (expression, stored or virtual), default as an expression.
- [ ] **Constraints:** check expression, foreign-key match type, deferrable and initially deferred, not valid.
- [ ] **Indexes:** key elements (column or expression, order, nulls, operator class, collation), `INCLUDE`, predicate, method, `NULLS NOT DISTINCT`.
- [ ] **Sequences:** a structured body instead of `Generic`: type, start, increment, minimum, maximum, cache, cycle, owned by.
- [ ] **Views:** check option and security barrier, alongside the columns and definition they already have.
- [ ] **Engine details:**
  - CockroachDB: hash-sharded indexes, `STORING`, column families, the hidden `rowid`.
  - SQLite: `STRICT`, `WITHOUT ROWID`, `AUTOINCREMENT`, and the table's original `CREATE` text.
- [ ] **Introspection** fills the new fields on all three engines; CockroachDB catalog queries stay filtered by regclass OID.
- [ ] **Cached models.** Bump `MODEL_VERSION`. Blobs of the old version are already discarded and introspected again (ADR-019); check that this happens without a visible error.
- [ ] **Random schema generator** for the core kinds, per dialect, behind a `testing` feature (crate per ADR-059). It produces schemas each engine accepts, and it shrinks.

## Tests

- Conformance on PostgreSQL, CockroachDB and SQLite: a fixture with every core feature introspects to the expected model (snapshot).
- Unit: codec round trip; a blob of the old version is discarded.
- Property: generated schemas are valid by construction (every reference resolves).

## Acceptance

For a fixture schema that uses every core feature, each engine's introspected model matches its snapshot field by field, and nothing the generator in 14e needs is left in text-only fields.

## Implementation notes

- CockroachDB column families and the true sequence type and cache come from `SHOW CREATE`, read only by
  `SessionHandle::read_create_details`. DDL generation and compare must call it; browsing does not (it is slow).
- The generator (`saveslot-schema::generate`, feature `testing`) is valid by construction. That a server accepts
  what it produces is not yet checked: there is no `CREATE` emitter until 14e. It covers a smaller set of
  features than the conformance fixture.
