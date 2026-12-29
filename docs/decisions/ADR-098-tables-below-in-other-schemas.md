# ADR-098: What is below a table, across schemas, and reading model version 6

- **Status:** Accepted (v0.10). Extends ADR-019 and ADR-068.

## Context

Schema compare promises that a script loses only what a ticked row names. Two relations between PostgreSQL tables broke that, because a comparison holds one schema per side and neither was in the model:

- `ALTER TABLE t DROP COLUMN b` also drops `b`, with its values, from every table that inherits from `t` (`INHERITS`).
- `DROP TABLE p` on a partitioned table drops its partitions in other schemas too, and dropping a column takes it from them.

A link from the child to its parent does not help: it would be in the schema that is not read.

## Decision

1. **`SchemaModel::below`** lists every link from a parent to a child below the tables of the schema, at any depth and in any schema, from `pg_inherits` (`model_below.sql`). A partitioned table's children are its partitions; any other table's are the tables that inherit from it. No columns are listed, since a child always has all of its parent's.
2. **`None` is "nobody looked"**: a model of version 6, files, and engines without such links. It is not the same as an empty list. A warning about a partitioned table then says that other schemas were not checked.
3. **The fingerprint covers it.** The links, and the names of the tables and schemas they lead to, are part of the PostgreSQL fingerprint: a partition attached or renamed in another schema changes nothing else in this one.
4. **Partitions are named.** PostgreSQL refuses `ONLY` on a partitioned table, so its partitions cannot be spared. The warning of the change names each one that the comparison does not hold. One that it holds has a change of its own, or is refused by the check of ADR-068.
5. **Tables that inherit keep the column.** `DROP COLUMN` is written as `ALTER TABLE ONLY` when a table inherits from this one, or when nobody looked. The column then belongs to the child itself. A child in the compared schema that should lose it too has its own row, which needs the parent's: the server refuses to drop an inherited column first. The table dialog uses the same generator, so it does the same.
6. **Changes that reach the children anyway** (a new type that can lose data, a column replaced by a generated one) name every table they reach.
7. **Version 6 is read.** `MODEL_VERSION` is 7, and ADR-019 would drop every older model. Snapshots are the user's own and cannot be read again from the server, so blobs of version 6 are decoded with `below: None`. `below` is the last field, so version 6 is the same bytes without it, and the reader is one struct. Real blobs of version 6 are kept as test fixtures.

## Rejected

- **Delete the column in the children and name them.** One tick would delete the data of several tables, although PostgreSQL can leave it.
- **Read the other schemas for a comparison.** Slow on large databases, and a snapshot has only its own.
- **The list on each table.** The version 6 reader would need its own copy of `TableBody`, `Body` and `Object`.

## Consequences

- Whoever changes a type inside `SchemaModel` has to keep a copy of the old one for version 6, or let it go. The fixture test fails otherwise.
- SaveSlot 0.9 lists a snapshot of version 7 as unreadable. Its cache drops models of version 7 and reads those schemas again.
- A PostgreSQL cache from 0.9 loads, and is read again at the next refresh because its fingerprint differs.
- A dropped check constraint still goes from the tables that inherit it, unnamed. No rows are lost; the user page says so.
- A child whose parent is in a schema that is not compared cannot lose an inherited column by its own row: the server refuses, and nothing is changed.
