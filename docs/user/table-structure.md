# Table structure

The **Structure** view of a table shows what the server reports about it:

- Columns (type, nullability, default, generated/identity, comment) — CockroachDB's hidden `rowid` is marked hidden.
- Primary key, unique constraints, foreign keys (outgoing and *referenced by*), check constraints.
- Indexes (key columns or expressions, `INCLUDE`/`STORING`, predicate, method, size where the server reports it).
- Partitions (PostgreSQL), view definitions, and the DDL for the relation.

Use the **Copy DDL** button to copy the generated DDL. The DDL is reconstructed from the catalog; constructs SaveSlot cannot reproduce (for example exclusion constraints or storage parameters) are listed in a header comment rather than silently dropped.

The structure also decides whether rows can be edited: see [Editing data](editing-data.md).
