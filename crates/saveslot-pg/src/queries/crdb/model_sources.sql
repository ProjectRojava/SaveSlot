-- View texts come from pg_views and pg_matviews: CockroachDB's pg_get_viewdef(oid) can return the
-- text of a same-named view of another schema.
-- Object model, level 3 (CockroachDB: no rules). $1 = schema oid. Definitions: kind, oid, definition.
select 'view', c.oid::text,
       'CREATE ' || case when c.relkind = 'm' then 'MATERIALIZED ' else '' end || 'VIEW '
       || quote_ident(n.nspname) || '.' || quote_ident(c.relname) || E' AS\n' || coalesce(v.definition, m.definition)
  from pg_catalog.pg_class c join pg_catalog.pg_namespace n on n.oid = c.relnamespace
  left join pg_catalog.pg_views v on v.schemaname = n.nspname and v.viewname = c.relname
  left join pg_catalog.pg_matviews m on m.schemaname = n.nspname and m.matviewname = c.relname
 where c.relnamespace = $1::text::oid and c.relkind in ('v', 'm')
union all
select 'trigger', g.oid::text, pg_get_triggerdef(g.oid)
  from pg_catalog.pg_trigger g join pg_catalog.pg_class c on c.oid = g.tgrelid
 where c.relnamespace = $1::text::oid and not g.tgisinternal
union all
select 'policy', p.oid::text,
       'CREATE POLICY ' || quote_ident(p.polname) || ' ON ' || quote_ident(n.nspname) || '.' || quote_ident(c.relname)
       || ' AS ' || case when p.polpermissive then 'PERMISSIVE' else 'RESTRICTIVE' end
       || ' FOR ' || case p.polcmd when 'r' then 'SELECT' when 'a' then 'INSERT' when 'w' then 'UPDATE' when 'd' then 'DELETE' else 'ALL' end
       || ' TO ' || coalesce((select string_agg(case when r.oid = 0 then 'public' else quote_ident(pg_get_userbyid(r.oid)) end, ', ' order by r.oid)
                              from unnest(p.polroles) as r(oid)), 'public')
       || coalesce(' USING (' || pg_get_expr(p.polqual, p.polrelid) || ')', '')
       || coalesce(' WITH CHECK (' || pg_get_expr(p.polwithcheck, p.polrelid) || ')', '')
  from pg_catalog.pg_policy p
  join pg_catalog.pg_class c on c.oid = p.polrelid
  join pg_catalog.pg_namespace n on n.oid = c.relnamespace
 where c.relnamespace = $1::text::oid
union all
select 'type', t.oid::text,
       case t.typtype
         when 'e' then 'CREATE TYPE ' || quote_ident(n.nspname) || '.' || quote_ident(t.typname) || ' AS ENUM ('
              || (select string_agg(quote_literal(e.enumlabel), ', ' order by e.enumsortorder) from pg_catalog.pg_enum e where e.enumtypid = t.oid) || ')'
         when 'd' then 'CREATE DOMAIN ' || quote_ident(n.nspname) || '.' || quote_ident(t.typname) || ' AS '
              || format_type(t.typbasetype, t.typtypmod) || coalesce(' DEFAULT ' || t.typdefault, '')
              || case when t.typnotnull then ' NOT NULL' else '' end
              || coalesce((select string_agg(' ' || pg_get_constraintdef(k.oid), '') from pg_catalog.pg_constraint k where k.contypid = t.oid), '')
         when 'c' then 'CREATE TYPE ' || quote_ident(n.nspname) || '.' || quote_ident(t.typname) || ' AS ('
              || (select string_agg(quote_ident(a.attname) || ' ' || format_type(a.atttypid, a.atttypmod), ', ' order by a.attnum)
                    from pg_catalog.pg_attribute a where a.attrelid = t.typrelid and a.attnum > 0 and not a.attisdropped) || ')'
         when 'r' then 'CREATE TYPE ' || quote_ident(n.nspname) || '.' || quote_ident(t.typname) || ' AS RANGE (SUBTYPE = '
              || (select format_type(r.rngsubtype, null) from pg_catalog.pg_range r where r.rngtypid = t.oid) || ')'
       end
  from pg_catalog.pg_type t join pg_catalog.pg_namespace n on n.oid = t.typnamespace
 where t.typnamespace = $1::text::oid and t.typtype in ('e', 'd', 'c', 'r')
   and (t.typtype <> 'c' or exists (select 1 from pg_catalog.pg_class k where k.oid = t.typrelid and k.relkind = 'c'))
