-- Object model, level 2. $1 = schema oid. What partitions have from their parent: relation oid,
-- name of the constraint or index.
select c.oid::text, k.conname::text
  from pg_catalog.pg_class c join pg_catalog.pg_constraint k on k.conrelid = c.oid
 where c.relnamespace = $1::text::oid and c.relispartition and k.coninhcount > 0
union
select c.oid::text, x.relname::text
  from pg_catalog.pg_class c
  join pg_catalog.pg_index i on i.indrelid = c.oid
  join pg_catalog.pg_class x on x.oid = i.indexrelid
  join pg_catalog.pg_inherits h on h.inhrelid = x.oid
 where c.relnamespace = $1::text::oid and c.relispartition
