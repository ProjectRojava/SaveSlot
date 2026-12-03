-- $1 = schema, $2 = view or materialized view.
select pg_get_viewdef(c.oid, true)::text
from pg_catalog.pg_class c
join pg_catalog.pg_namespace n on n.oid = c.relnamespace
where c.oid = (quote_ident($1) || '.' || quote_ident($2))::regclass::oid
