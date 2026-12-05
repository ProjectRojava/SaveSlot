-- Object model: schema change detector (ADR-019), CockroachDB. $1 = schema oid. One text value.
-- CockroachDB's catalogs have no row versions, and crdb_internal (descriptor versions) is restricted
-- to sessions that opt in to unsupported internals, so this hashes the definitions themselves:
-- cheaper than loading the schema (no rows leave the server) and exact for everything it covers.
select md5(coalesce(string_agg(x.v, chr(30) order by x.v), '')) from (
    select 'c' || c.oid::text || ':' || c.relname::text || ':' || c.relkind::text || ':' || pg_get_userbyid(c.relowner)::text
           || ':' || coalesce(c.relacl::text, '') || ':' || coalesce(obj_description(c.oid, 'pg_class'), '') v
      from pg_catalog.pg_class c where c.relnamespace = $1::text::oid
    union all
    select 'a' || a.attrelid::text || ':' || a.attnum::text || ':' || a.attname::text || ':' || format_type(a.atttypid, a.atttypmod)
           || ':' || a.attnotnull::text || ':' || coalesce(pg_get_expr(d.adbin, d.adrelid), '') || ':' || a.attidentity::text
           || ':' || a.attgenerated::text || ':' || coalesce(col_description(a.attrelid, a.attnum), '')
      from pg_catalog.pg_attribute a
      join pg_catalog.pg_class c on c.oid = a.attrelid
      left join pg_catalog.pg_attrdef d on d.adrelid = a.attrelid and d.adnum = a.attnum
     where c.relnamespace = $1::text::oid and a.attnum > 0 and not a.attisdropped
    union all
    select 'k' || k.conrelid::text || ':' || k.conname::text || ':' || pg_get_constraintdef(k.oid)
      from pg_catalog.pg_constraint k join pg_catalog.pg_class c on c.oid = k.conrelid where c.relnamespace = $1::text::oid
    union all
    select 'i' || i.indexrelid::text || ':' || pg_get_indexdef(i.indexrelid)
      from pg_catalog.pg_index i join pg_catalog.pg_class c on c.oid = i.indrelid where c.relnamespace = $1::text::oid
    union all
    select 'p' || p.oid::text || ':' || p.proname::text || ':' || pg_get_function_arguments(p.oid) || ':' || p.prosrc
      from pg_catalog.pg_proc p where p.pronamespace = $1::text::oid
    union all
    select 't' || t.oid::text || ':' || t.typname::text || ':' || t.typtype::text
           || ':' || coalesce((select string_agg(e.enumlabel::text, ',' order by e.enumsortorder) from pg_catalog.pg_enum e where e.enumtypid = t.oid), '')
      from pg_catalog.pg_type t where t.typnamespace = $1::text::oid
    union all
    select 'v' || c.oid::text || ':' || pg_get_viewdef(c.oid)
      from pg_catalog.pg_class c where c.relnamespace = $1::text::oid and c.relkind in ('v', 'm')
) x
