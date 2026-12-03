-- $1 = schema, $2 = relation. relkind, comment, partition key, partition bound, parent schema, parent name.
select c.relkind::text,
       obj_description(c.oid, 'pg_class')::text,
       case when c.relkind = 'p' then pg_get_partkeydef(c.oid) end::text,
       case when c.relispartition then pg_get_expr(c.relpartbound, c.oid) end::text,
       pn.nspname::text,
       parent.relname::text
from pg_catalog.pg_class c
join pg_catalog.pg_namespace n on n.oid = c.relnamespace
left join pg_catalog.pg_inherits i on i.inhrelid = c.oid and c.relispartition
left join pg_catalog.pg_class parent on parent.oid = i.inhparent
left join pg_catalog.pg_namespace pn on pn.oid = parent.relnamespace
where c.oid = (quote_ident($1) || '.' || quote_ident($2))::regclass::oid
