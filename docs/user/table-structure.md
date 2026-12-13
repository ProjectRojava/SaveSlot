# Table structure

The **Structure** view of a table shows what the server reports about it.

At the top, a summary names the table and its kind, says whether its rows can be edited (green, with the key used) or are read-only (amber, with the reason), shows its comment, and counts its columns, keys and constraints, foreign keys, references from other tables and indexes.

Below it, each part is a card. Click a card's header to fold it away or open it again.

- **Columns:** number, name, type, whether it is **NOT NULL**, its default or generated expression, and notes (collation, comment). A key icon marks primary key columns and a link icon marks foreign key columns; hover the link icon to see which table it points to. CockroachDB's hidden `rowid` is marked **hidden**.
- **Keys and constraints:** the primary key, unique constraints and check constraints, each with a coloured kind label and its definition.
- **Foreign keys:** columns of this table that point to other tables. Click a table name to open it.
- **Referenced by:** other tables whose columns point here, shown as *their column → ours*. Long lists show their first 25 rows; click **Show all** for the rest.
- For both kinds of foreign key, **Actions** shows what happens when the referenced row changes. Only actions other than the default (`NO ACTION`) are listed. **ON DELETE CASCADE** is red because deleting one row also deletes the rows that point to it; **SET NULL** and **SET DEFAULT** are amber.
- **Indexes:** name, key columns or expressions with `INCLUDE`/`STORING`, whether it is primary or unique, its method, its size where the server reports it, and the condition of a partial index.
- **Partitions** (PostgreSQL) and view definitions.

Names, types and definitions too long for their column are cut short; hover them to read them in full. The **DDL** tab shows the statement that creates the relation.

Use the **Copy DDL** button to copy the generated DDL. On PostgreSQL the DDL is written from the catalog, with storage parameters, tablespace and a partition's own indexes. Its first line names the server it was written from and what it leaves out: triggers, rules, policies, grants and ownership. CockroachDB and SQLite show the server's own `CREATE` text.

The structure also decides whether rows can be edited: see [Editing data](editing-data.md).
