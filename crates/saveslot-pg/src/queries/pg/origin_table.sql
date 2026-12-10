-- $1 = a table's oid as text (a result column's origin, Phase 12j). One row per live column:
-- schema, table, column number and name. Filtered by oid, which CockroachDB serves quickly too,
-- so it uses this file.
select n.nspname, c.relname, a.attnum::text, a.attname
from pg_catalog.pg_class c
join pg_catalog.pg_namespace n on n.oid = c.relnamespace
join pg_catalog.pg_attribute a on a.attrelid = c.oid
where c.oid = $1::text::oid
  and a.attnum > 0
  and not a.attisdropped
order by a.attnum
