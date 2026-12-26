# ADR-072: The table form reads the table and its dependents only

- **Status:** Accepted (v0.7).

## Context

The table form (Phase 14g, ADR-071) was filled from a read of the table's whole schema at `Sources`. On CockroachDB every catalog query filtered by schema builds the catalog of the whole database, and a form on a remote cluster took minutes to open. Filtered by oid, the same queries take about 20 ms each.

## Decision

1. **The form reads a set of relations, not the schema.** `ModelScope` finds, by oid from the table's regclass: the table, the views that read it and the views over those (through `pg_depend` and the `_RETURN` rules), the sequences it owns, its partitions and the tables whose foreign keys point at it, all within the table's schema. These are what a change to the table can rename, rebuild or carry along.
2. **The ordinary model queries are narrowed, not rewritten by hand.** `catalog::narrowed` turns each query's schema filter on relations into `oid = any($1)` and its filters on routines, types, collations, operators, extensions and the schema into a filter that matches nothing, so the narrowed read is built by the same `Builder` from the same SQL. A unit test checks that no schema filter is left in any query the form runs. Routines, types and the fingerprint are not read.
3. **Both sides of every comparison are narrowed reads**: the form's base and the read before Execute, so `changed_on_server` compares like with like. A relation that starts or stops depending on the table between the two shows as a change on the server.
4. **A new table reads nothing.** Foreign-key targets come from the explorer's model.
5. **SQLite reads the whole schema**: it is a local file. MySQL and MariaDB do too: they have no oids to narrow by, and read a schema quickly. `changed_on_server` compares the table and the same dependents as above there as well, found in the model by name, so a change elsewhere in the schema does not ask for a second confirmation.
6. A conformance test checks, on every engine, that for each kind of change a form filled from the narrowed read writes exactly the statements one filled from the whole schema writes, with views over views, a trigger, an owned sequence, foreign keys both ways and (PostgreSQL) a partitioned table.

## Consequences

Renaming a table, or naming a new table or partition, onto a name already used in the schema is no longer caught by the form: the server refuses it with its own error (42P07) and nothing runs. Views in other schemas that read the table were not part of the schema read either. Generate SQL, schema compare and the other object dialogs still read whole schemas.
