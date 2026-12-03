-- $1 = schema, $2 = partitioned table. Partitions with their bounds.
select c.relname::text, pg_get_expr(c.relpartbound, c.oid)::text
from pg_catalog.pg_inherits i
join pg_catalog.pg_class c on c.oid = i.inhrelid
join pg_catalog.pg_class p on p.oid = i.inhparent
join pg_catalog.pg_namespace n on n.oid = p.relnamespace
where n.nspname = $1 and p.relname = $2
order by c.relname
