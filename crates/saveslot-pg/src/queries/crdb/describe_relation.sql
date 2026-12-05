-- $1 = schema, $2 = relation. CockroachDB has no inheritance-based partitioning: those columns are null.
select c.relkind::text,
       obj_description(c.oid, 'pg_class')::text,
       null::text, null::text, null::text, null::text
from pg_catalog.pg_class c
where c.oid = (quote_ident($1) || '.' || quote_ident($2))::regclass::oid
