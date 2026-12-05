-- Object model: on-demand sizes of one relation. $1 = schema name, $2 = relation name.
-- Total (table, indexes, TOAST), the table's own pages, and its indexes, in bytes.
select pg_total_relation_size(c.oid)::text, pg_relation_size(c.oid)::text, pg_indexes_size(c.oid)::text
  from pg_catalog.pg_class c
  join pg_catalog.pg_namespace n on n.oid = c.relnamespace
 where n.nspname = $1 and c.relname = $2
