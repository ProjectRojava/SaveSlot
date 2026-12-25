# ADR-058: What counts as a schema change

- **Status:** Accepted (Phase 14a).

## Context

Schema compare and the modify dialogs both compute "model B minus model A". The two sides can come from different servers, or from DDL files, so the same schema is often spelled two ways, and object ids (OIDs) mean nothing across sides.

## Decision

1. **Identity** is kind, schema and name, never the OID. Routines also use their argument types, so overloads stay apart.
2. **Children of a table** (columns, constraints, indexes) match by name within their table. SQLite constraints often have no name: those match by kind, columns and definition.
3. **Renames are suggestions only.** A dropped and a created table with the same columns (or a dropped and a created column of the same type and position) is reported as "possibly renamed". The changes stay a drop and a create unless the user acts.
4. **Normalisation before comparing.**
   - Types go through `saveslot_core::type_map`'s normaliser, so `int4`, `integer` and `INT` (PostgreSQL) are one type.
   - Defaults, check expressions, index predicates and view definitions are compared as normalised tokens: comments and whitespace removed, unquoted words case-folded, redundant outer parentheses and trailing `::type` casts on literals removed. Text is never compared raw.
5. **Compared:** everything that changes behaviour or data (types, nullability, defaults, identity and generated expressions, constraints, index keys and predicates, sequence options, view definitions). **Ignored:** object ids, introspection times, statistics, and column order. Comments and owners are compared by default and can be switched off.
6. **Model level.** Tables, constraints, indexes and sequences need `Structure`; view and routine bodies need `Sources`. A side that lacks the level is an error, not "no difference".
7. **Cross-engine compares** are allowed between PostgreSQL and CockroachDB. Any other pair is refused: types and expressions do not translate reliably enough for a migration script.

## Consequences

- Two spellings of an expression that the normaliser does not equate show as a change. That is a visible false positive, preferred over hiding a real difference.
- A rename applied as drop and create loses data, which is why the drop is flagged destructive and unchecked by default (14o).

## Note (14d)

Comparing a live PostgreSQL schema with its CockroachDB copy needed three more rules: `!=` is `<>`; in view text, the view's own database and schema names in front of a relation are dropped; and parentheses around a single operand of `AND`/`OR` are dropped. Casts on literals are ignored even where they change the result (`1::numeric / 3`).

## Note (SQLite key columns)

SQLite lets a primary key column hold NULL unless `NOT NULL` is declared. It never does when the table is `STRICT` or `WITHOUT ROWID`, or when the column is the rowid (the only key column, declared `INTEGER`, but not `INTEGER PRIMARY KEY DESC`). The SQLite model has what the table declares (`pragma_table_xinfo`), and `TableBody::takes_null` says what it allows. Nullability is compared by the second, and the generated DDL writes the first. Models from before this rule have every key column as `NOT NULL`: cached ones are read again (the schema fingerprint has a new prefix), while a saved snapshot can show a difference in a key column.
