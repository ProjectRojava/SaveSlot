-- Routines whose body holds the mark $1: oid, input arguments as JSON [[schema, type], ...].
select p.oid::text,
       (select coalesce(json_agg(json_build_array(tn.nspname, format_type(t.oid, null)) order by a.ord), '[]')
          from unnest(p.proargtypes) with ordinality a(oid, ord)
          join pg_catalog.pg_type t on t.oid = a.oid
          join pg_catalog.pg_namespace tn on tn.oid = t.typnamespace)::text
  from pg_catalog.pg_proc p
 where position($1::text in p.prosrc) > 0
