-- Object model, level 2. $1 = schema oid. Constraints of the schema's tables: relation oid, name,
-- type, definition, columns (chr(31)-joined), referenced schema, referenced table, referenced
-- columns, deferrable, validated.
select con.conrelid::text, con.conname::text, con.contype::text,
       pg_get_constraintdef(con.oid)::text,
       (select string_agg(a.attname::text, chr(31) order by k.ord)
          from unnest(con.conkey) with ordinality as k(attnum, ord)
          join pg_catalog.pg_attribute a on a.attrelid = con.conrelid and a.attnum = k.attnum),
       fn.nspname::text, fc.relname::text,
       (select string_agg(a.attname::text, chr(31) order by k.ord)
          from unnest(con.confkey) with ordinality as k(attnum, ord)
          join pg_catalog.pg_attribute a on a.attrelid = con.confrelid and a.attnum = k.attnum),
       con.condeferrable::text, con.convalidated::text, con.condeferred::text, con.confmatchtype::text,
       case when con.contype = 'c' then pg_get_expr(con.conbin, con.conrelid)::text end
  from pg_catalog.pg_constraint con
  join pg_catalog.pg_class rc on rc.oid = con.conrelid
  left join pg_catalog.pg_class fc on fc.oid = con.confrelid
  left join pg_catalog.pg_namespace fn on fn.oid = fc.relnamespace
 where rc.relnamespace = $1::text::oid and con.contype in ('p', 'u', 'f', 'c', 'x')
 order by con.conrelid, con.conname
