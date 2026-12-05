-- Object model, level 1. $1 = oid of the schema (text). One row per object of the schema:
-- kind, catalog (class) oid, oid, name, owner, extra 1, extra 2.
-- Filtering by namespace oid (not name) keeps this fast on CockroachDB's virtual catalog.
select 'class', '1259', c.oid::text, c.relname::text, pg_get_userbyid(c.relowner)::text, c.relkind::text, null::text
  from pg_catalog.pg_class c
 where c.relnamespace = $1::text::oid and c.relkind in ('r', 'p', 'v', 'm', 'f', 'S')
union all
select 'proc', '1255', p.oid::text, p.proname::text, pg_get_userbyid(p.proowner)::text, p.prokind::text, null::text
  from pg_catalog.pg_proc p
 where p.pronamespace = $1::text::oid and p.prokind in ('f', 'p', 'a', 'w')
union all
select 'type', '1247', t.oid::text, t.typname::text, pg_get_userbyid(t.typowner)::text, t.typtype::text, null::text
  from pg_catalog.pg_type t
 where t.typnamespace = $1::text::oid and t.typcategory <> 'A'
   and (t.typtype in ('e', 'd', 'r', 'm')
        or (t.typtype = 'c' and exists (select 1 from pg_catalog.pg_class k where k.oid = t.typrelid and k.relkind = 'c'))
        or (t.typtype = 'b' and t.typelem = 0))
union all
select 'collation', '3456', o.oid::text, o.collname::text, pg_get_userbyid(o.collowner)::text, null::text, null::text
  from pg_catalog.pg_collation o
 where o.collnamespace = $1::text::oid
union all
select 'operator', '2617', o.oid::text,
       o.oprname::text || '(' || coalesce(o.oprleft::regtype::text, 'NONE') || ',' || coalesce(o.oprright::regtype::text, 'NONE') || ')',
       pg_get_userbyid(o.oprowner)::text, null::text, null::text
  from pg_catalog.pg_operator o
 where o.oprnamespace = $1::text::oid
union all
select 'trigger', '2620', g.oid::text, g.tgname::text, pg_get_userbyid(c.relowner)::text, c.relname::text, g.tgenabled::text || chr(58) || g.tgtype::text
  from pg_catalog.pg_trigger g
  join pg_catalog.pg_class c on c.oid = g.tgrelid
 where c.relnamespace = $1::text::oid and not g.tgisinternal
union all
select 'rule', '2618', r.oid::text, r.rulename::text, pg_get_userbyid(c.relowner)::text, c.relname::text, null::text
  from pg_catalog.pg_rewrite r
  join pg_catalog.pg_class c on c.oid = r.ev_class
 where c.relnamespace = $1::text::oid and r.rulename <> '_RETURN'
union all
select 'policy', '3256', p.oid::text, p.polname::text, pg_get_userbyid(c.relowner)::text, c.relname::text, null::text
  from pg_catalog.pg_policy p
  join pg_catalog.pg_class c on c.oid = p.polrelid
 where c.relnamespace = $1::text::oid
union all
select 'extension', '3079', e.oid::text, e.extname::text, pg_get_userbyid(e.extowner)::text, e.extversion::text, null::text
  from pg_catalog.pg_extension e
 where e.extnamespace = $1::text::oid
