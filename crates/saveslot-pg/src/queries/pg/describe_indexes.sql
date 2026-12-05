-- $1 = schema, $2 = relation. name, unique, primary, method, definition, backs a constraint, size in bytes.
select ic.relname::text,
       i.indisunique::text,
       i.indisprimary::text,
       (select am.amname::text from pg_catalog.pg_am am where am.oid = ic.relam),
       pg_get_indexdef(i.indexrelid)::text,
       exists (select 1 from pg_catalog.pg_constraint k where k.conindid = i.indexrelid and k.contype in ('p', 'u'))::text,
       pg_relation_size(i.indexrelid)::text
from pg_catalog.pg_index i
join pg_catalog.pg_class ic on ic.oid = i.indexrelid
where i.indrelid = (quote_ident($1) || '.' || quote_ident($2))::regclass::oid
order by ic.relname
