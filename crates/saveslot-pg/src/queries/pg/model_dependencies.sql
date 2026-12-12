-- Object model. $1 = schema oid. Edges from the objects of the schema to what they depend on:
-- from catalog, from oid, to catalog, to oid, type (n normal, a auto, i internal, e extension).
-- A view's dependencies are recorded on its rewrite rule; they are reported on the view.
-- Objects of pg_catalog and information_schema are not targets (every column would point at them),
-- and neither are array types or the row types of tables, which are not model objects.
with src(cls, oid) as (
    select 1259, c.oid from pg_catalog.pg_class c where c.relnamespace = $1::text::oid and c.relkind in ('r', 'p', 'v', 'm', 'f', 'S')
    union all select 1255, p.oid from pg_catalog.pg_proc p where p.pronamespace = $1::text::oid
    union all select 1247, t.oid from pg_catalog.pg_type t where t.typnamespace = $1::text::oid and (t.typcategory <> 'A' and (t.typtype in ('e', 'd', 'r', 'm') or (t.typtype = 'c' and exists (select 1 from pg_catalog.pg_class k where k.oid = t.typrelid and k.relkind = 'c')) or (t.typtype = 'b' and t.typelem = 0)))
    union all select 2620, g.oid from pg_catalog.pg_trigger g join pg_catalog.pg_class c on c.oid = g.tgrelid where c.relnamespace = $1::text::oid and not g.tgisinternal
), edges as (
    select s.cls, s.oid, d.refclassid::int8 as rcls, d.refobjid as roid, d.deptype
      from src s join pg_catalog.pg_depend d on d.classid = s.cls and d.objid = s.oid
    union all
    select 1259, r.ev_class, d.refclassid::int8, d.refobjid, d.deptype
      from pg_catalog.pg_rewrite r
      join pg_catalog.pg_class c on c.oid = r.ev_class
      join pg_catalog.pg_depend d on d.classid = 2618 and d.objid = r.oid
     where c.relnamespace = $1::text::oid and r.rulename = '_RETURN'
    union all
    -- Column defaults and constraints: reported on their table, so that dropping a sequence,
    -- function or type lists the tables CASCADE would change.
    select 1259, a.adrelid, d.refclassid::int8, d.refobjid, 'n'
      from pg_catalog.pg_attrdef a
      join pg_catalog.pg_class c on c.oid = a.adrelid
      join pg_catalog.pg_depend d on d.classid = 2604 and d.objid = a.oid
     where c.relnamespace = $1::text::oid
    union all
    select 1259, k.conrelid, d.refclassid::int8, d.refobjid, 'n'
      from pg_catalog.pg_constraint k
      join pg_catalog.pg_class c on c.oid = k.conrelid
      join pg_catalog.pg_depend d on d.classid = 2606 and d.objid = k.oid
     where c.relnamespace = $1::text::oid and d.deptype = 'n'
       -- A foreign key also points at the referenced unique index, which is not a model object.
       and not exists (select 1 from pg_catalog.pg_class i
                        where d.refclassid = 1259 and i.oid = d.refobjid and i.relkind in ('i', 'I'))
)
select distinct e.cls::text, e.oid::text, e.rcls::text, e.roid::text, e.deptype::text
  from edges e
 where e.deptype in ('n', 'a', 'i', 'e')
   and not (e.cls = e.rcls and e.oid = e.roid)
   and (e.rcls = 3079
        or (e.rcls = 1259 and exists (select 1 from pg_catalog.pg_class k join pg_catalog.pg_namespace kn on kn.oid = k.relnamespace
                                      where k.oid = e.roid and kn.nspname not in ('pg_catalog', 'information_schema')))
        or (e.rcls = 1255 and exists (select 1 from pg_catalog.pg_proc k join pg_catalog.pg_namespace kn on kn.oid = k.pronamespace
                                      where k.oid = e.roid and kn.nspname not in ('pg_catalog', 'information_schema')))
        or (e.rcls = 1247 and exists (select 1 from pg_catalog.pg_type t join pg_catalog.pg_namespace kn on kn.oid = t.typnamespace
                                      where t.oid = e.roid and kn.nspname not in ('pg_catalog', 'information_schema') and (t.typcategory <> 'A' and (t.typtype in ('e', 'd', 'r', 'm') or (t.typtype = 'c' and exists (select 1 from pg_catalog.pg_class k where k.oid = t.typrelid and k.relkind = 'c')) or (t.typtype = 'b' and t.typelem = 0))))))
 order by 1, 2, 3, 4
