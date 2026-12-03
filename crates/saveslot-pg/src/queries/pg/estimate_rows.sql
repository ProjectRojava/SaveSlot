-- $1 = schema name, $2 = table name
select case when c.reltuples < 0 then null else c.reltuples::bigint::text end as estimated_rows
from pg_catalog.pg_class c
join pg_catalog.pg_namespace n on n.oid = c.relnamespace
where n.nspname = $1 and c.relname = $2
