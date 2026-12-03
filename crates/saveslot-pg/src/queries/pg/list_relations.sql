-- $1 = schema name
select c.relname::text                                          as name,
       c.relkind::text                                          as kind,
       pn.nspname::text                                         as parent_schema,
       parent.relname::text                                     as parent_name,
       case when c.reltuples < 0 then null else c.reltuples::bigint::text end as estimated_rows,
       obj_description(c.oid, 'pg_class')::text                 as comment
from pg_catalog.pg_class c
join pg_catalog.pg_namespace n on n.oid = c.relnamespace
left join pg_catalog.pg_inherits i on i.inhrelid = c.oid and c.relispartition
left join pg_catalog.pg_class parent on parent.oid = i.inhparent
left join pg_catalog.pg_namespace pn on pn.oid = parent.relnamespace
where n.nspname = $1
  and c.relkind in ('r', 'p', 'v', 'm', 'f')
order by c.relname
