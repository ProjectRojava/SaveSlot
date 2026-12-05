-- Object model, level 3 (CockroachDB: pg_description uses virtual catalog oids, so ask the comment
-- functions). $1 = schema oid. Comments: catalog oid, object oid, sub-id, text.
select '1259', c.oid::text, '0', obj_description(c.oid, 'pg_class')::text
  from pg_catalog.pg_class c
 where c.relnamespace = $1::text::oid and obj_description(c.oid, 'pg_class') is not null
union all
select '1259', a.attrelid::text, a.attnum::text, col_description(a.attrelid, a.attnum)::text
  from pg_catalog.pg_attribute a join pg_catalog.pg_class c on c.oid = a.attrelid
 where c.relnamespace = $1::text::oid and a.attnum > 0 and col_description(a.attrelid, a.attnum) is not null
