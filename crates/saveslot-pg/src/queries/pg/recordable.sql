-- PL/pgSQL routines a run may reach. $1 = oid of one to read in any case, or ''. $2 = routine
-- names and $3 = tables with triggers, both JSON arrays of [schema or null, name].
with routine as (select r->>0 as nsp, r->>1 as name from json_array_elements($2::text::json) r),
     tab as (select t->>0 as nsp, t->>1 as name from json_array_elements($3::text::json) t)
select p.oid::text, n.nspname::text, p.proname::text, p.prokind::text,
       pg_catalog.pg_get_functiondef(p.oid)::text,
       (select coalesce(json_agg(json_build_array(tn.nspname, format_type(t.oid, null)) order by a.ord), '[]')
          from unnest(p.proargtypes) with ordinality a(oid, ord)
          join pg_catalog.pg_type t on t.oid = a.oid
          join pg_catalog.pg_namespace tn on tn.oid = t.typnamespace)::text,
       pg_catalog.pg_get_userbyid(p.proowner)::text,
       pg_catalog.pg_has_role(p.proowner, 'USAGE')::text,
       pg_catalog.has_schema_privilege(n.oid, 'CREATE')::text
  from pg_catalog.pg_proc p
  join pg_catalog.pg_namespace n on n.oid = p.pronamespace
  join pg_catalog.pg_language l on l.oid = p.prolang
 where l.lanname = 'plpgsql'
   and (p.oid::text = $1::text
        or n.nspname not in ('pg_catalog', 'information_schema')
           and (exists (select from routine r
                         where r.name = p.proname and coalesce(r.nsp, n.nspname) = n.nspname)
                or p.oid in (select g.tgfoid
                               from pg_catalog.pg_trigger g
                               join pg_catalog.pg_class c on c.oid = g.tgrelid
                               join pg_catalog.pg_namespace cn on cn.oid = c.relnamespace
                               join tab on tab.name = c.relname
                                       and coalesce(tab.nsp, cn.nspname) = cn.nspname
                              where not g.tgisinternal and g.tgenabled in ('O', 'A'))))
 order by n.nspname, p.proname, p.oid
