-- $1 = schema, $2 = relation. CockroachDB: every unique index is a constraint; sizes are not available.
select ic.relname::text,
       i.indisunique::text,
       i.indisprimary::text,
       (select am.amname::text from pg_catalog.pg_am am where am.oid = ic.relam),
       pg_get_indexdef(i.indexrelid)::text,
       i.indisunique::text,
       null::text
from pg_catalog.pg_index i
join pg_catalog.pg_class ic on ic.oid = i.indexrelid
where i.indrelid = (quote_ident($1) || '.' || quote_ident($2))::regclass::oid
order by ic.relname
