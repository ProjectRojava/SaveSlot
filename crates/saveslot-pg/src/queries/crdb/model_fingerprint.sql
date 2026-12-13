-- Object model: schema change detector (ADR-019), CockroachDB. $1 = schema oid. One text value.
-- CockroachDB's catalogs have no row versions, and crdb_internal (descriptor versions) is restricted
-- to sessions that opt in to unsupported internals, so this hashes the definitions themselves:
-- cheaper than loading the schema (no rows leave the server) and exact for everything it covers.
-- Comments come from pg_description and attributes only from real relations: the comment functions
-- and the attribute scan of index/sequence relations took seconds on a schema of 500 tables.
select md5(coalesce(string_agg(x.v, chr(30) order by x.v), '')) from (
    select 'c' || c.oid::text || ':' || c.relname::text || ':' || c.relkind::text || ':' || pg_get_userbyid(c.relowner)::text
           || ':' || coalesce(c.relacl::text, '') || ':' || coalesce(od.description, '') v
      from pg_catalog.pg_class c
      left join pg_catalog.pg_description od on od.objoid = c.oid and od.objsubid = 0
                                            and od.classoid = 'pg_catalog.pg_class'::regclass::oid
     where c.relnamespace = $1::text::oid
    union all
    select 'a' || a.attrelid::text || ':' || a.attnum::text || ':' || a.attname::text || ':' || format_type(a.atttypid, a.atttypmod)
           || ':' || a.attnotnull::text || ':' || coalesce(d.adbin::text, '') || ':' || a.attidentity::text
           || ':' || a.attgenerated::text || ':' || coalesce(cd.description, '')
      from pg_catalog.pg_attribute a
      join pg_catalog.pg_class c on c.oid = a.attrelid
      left join pg_catalog.pg_description cd on cd.objoid = a.attrelid and cd.objsubid = a.attnum
                                            and cd.classoid = 'pg_catalog.pg_class'::regclass::oid
      left join pg_catalog.pg_attrdef d on d.adrelid = a.attrelid and d.adnum = a.attnum
     where c.relnamespace = $1::text::oid and c.relkind in ('r', 'p', 'v', 'm', 'f')
       and a.attnum > 0 and not a.attisdropped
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
    -- Not pg_get_viewdef(oid), which can return another schema's view of the same name.
    select 'v' || c.oid::text || ':' || coalesce(v.definition, m.definition)
      from pg_catalog.pg_class c join pg_catalog.pg_namespace n on n.oid = c.relnamespace
      left join pg_catalog.pg_views v on v.schemaname = n.nspname and v.viewname = c.relname
      left join pg_catalog.pg_matviews m on m.schemaname = n.nspname and m.matviewname = c.relname
     where c.relnamespace = $1::text::oid and c.relkind in ('v', 'm')
) x
