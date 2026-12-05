-- Object model, level 2. $1 = schema oid. Indexes of the schema's relations: relation oid, name,
-- unique, primary, method, definition.
select i.indrelid::text, ic.relname::text, i.indisunique::text, i.indisprimary::text,
       (select am.amname::text from pg_catalog.pg_am am where am.oid = ic.relam),
       pg_get_indexdef(i.indexrelid)::text
  from pg_catalog.pg_index i
  join pg_catalog.pg_class ic on ic.oid = i.indexrelid
  join pg_catalog.pg_class c on c.oid = i.indrelid
 where c.relnamespace = $1::text::oid
 order by i.indrelid, ic.relname
