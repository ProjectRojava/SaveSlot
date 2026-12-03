-- $1 = schema name. CockroachDB partitioning is not inheritance based, so there is no parent.
-- Row estimates come from SHOW TABLES (crdb_internal is restricted for ordinary sessions).
select c.relname::text                                          as name,
       c.relkind::text                                          as kind,
       null::text                                               as parent_schema,
       null::text                                               as parent_name,
       case when c.relkind in ('r', 'p', 'm') then t.estimated_row_count::text end as estimated_rows,
       obj_description(c.oid, 'pg_class')::text                 as comment
from pg_catalog.pg_class c
join pg_catalog.pg_namespace n on n.oid = c.relnamespace
left join [show tables] t on t.schema_name = n.nspname and t.table_name = c.relname
where n.nspname = $1
  and c.relkind in ('r', 'p', 'v', 'm', 'f')
order by c.relname
