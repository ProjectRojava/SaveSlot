-- $1 = schema, $2 = relation. Constraints on the relation and foreign keys pointing at it.
-- name, type, definition, columns, own schema, own table, referenced schema, referenced table, referenced columns.
-- Column lists are joined with chr(31). The relation is resolved once to an oid (filtering on schema/table
-- names instead is several times slower on CockroachDB's virtual catalog tables).
select con.conname::text,
       con.contype::text,
       pg_get_constraintdef(con.oid)::text,
       (select string_agg(a.attname::text, chr(31) order by k.ord)
          from unnest(con.conkey) with ordinality as k(attnum, ord)
          join pg_catalog.pg_attribute a on a.attrelid = con.conrelid and a.attnum = k.attnum),
       rn.nspname::text,
       rc.relname::text,
       fn.nspname::text,
       fc.relname::text,
       (select string_agg(a.attname::text, chr(31) order by k.ord)
          from unnest(con.confkey) with ordinality as k(attnum, ord)
          join pg_catalog.pg_attribute a on a.attrelid = con.confrelid and a.attnum = k.attnum)
from pg_catalog.pg_constraint con
join pg_catalog.pg_class rc on rc.oid = con.conrelid
join pg_catalog.pg_namespace rn on rn.oid = rc.relnamespace
left join pg_catalog.pg_class fc on fc.oid = con.confrelid
left join pg_catalog.pg_namespace fn on fn.oid = fc.relnamespace
where con.contype in ('p', 'u', 'f', 'c') and con.conrelid = (quote_ident($1) || '.' || quote_ident($2))::regclass::oid
union
select con.conname::text,
       con.contype::text,
       pg_get_constraintdef(con.oid)::text,
       (select string_agg(a.attname::text, chr(31) order by k.ord)
          from unnest(con.conkey) with ordinality as k(attnum, ord)
          join pg_catalog.pg_attribute a on a.attrelid = con.conrelid and a.attnum = k.attnum),
       rn.nspname::text,
       rc.relname::text,
       fn.nspname::text,
       fc.relname::text,
       (select string_agg(a.attname::text, chr(31) order by k.ord)
          from unnest(con.confkey) with ordinality as k(attnum, ord)
          join pg_catalog.pg_attribute a on a.attrelid = con.confrelid and a.attnum = k.attnum)
from pg_catalog.pg_constraint con
join pg_catalog.pg_class rc on rc.oid = con.conrelid
join pg_catalog.pg_namespace rn on rn.oid = rc.relnamespace
left join pg_catalog.pg_class fc on fc.oid = con.confrelid
left join pg_catalog.pg_namespace fn on fn.oid = fc.relnamespace
where con.contype = 'f' and con.confrelid = (quote_ident($1) || '.' || quote_ident($2))::regclass::oid
order by 1
