-- Object model, level 2. $1 = schema oid. Partitioned tables (strategy and key) and partitions
-- (parent schema, parent table, bound): relation oid, key, parent schema, parent table, bound.
select c.oid::text,
       case when c.relkind = 'p' then pg_get_partkeydef(c.oid)::text end,
       pn.nspname::text, pc.relname::text,
       case when c.relispartition then pg_get_expr(c.relpartbound, c.oid)::text end
  from pg_catalog.pg_class c
  left join pg_catalog.pg_inherits i on i.inhrelid = c.oid and c.relispartition
  left join pg_catalog.pg_class pc on pc.oid = i.inhparent
  left join pg_catalog.pg_namespace pn on pn.oid = pc.relnamespace
 where c.relnamespace = $1::text::oid and (c.relkind = 'p' or c.relispartition)
