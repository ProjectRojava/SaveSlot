-- Object model: schema change detector (ADR-019). $1 = schema oid. One text value.
-- For each catalog that describes a schema's objects: row count, and the highest and the sum of the
-- row versions (xmin). Any DDL inserts, updates or deletes a row of one of these (a changed row
-- gets the newest xmin, a dropped one lowers the count and the sum), so the value changes.
-- xmin is compared as a number only for equality, never for order, so wraparound does not matter.
-- What is below the schema's tables (model_below.sql) can be in other schemas: 'below' covers the
-- links, and the names of those tables and their schemas.
with recursive below(parent, child) as (
    select i.inhparent, i.inhrelid
      from pg_catalog.pg_class c join pg_catalog.pg_inherits i on i.inhparent = c.oid
     where c.relnamespace = $1::text::oid and c.relkind in ('r', 'p', 'f')
    union
    select i.inhparent, i.inhrelid
      from below b join pg_catalog.pg_inherits i on i.inhparent = b.child
)
select md5(string_agg(t.k || ':' || t.n || ':' || t.mx || ':' || t.sm, ',' order by t.k)) from (
    select 'class' k, count(*) n, coalesce(max(xmin::text::bigint), 0) mx, coalesce(sum(xmin::text::bigint), 0) sm
      from pg_catalog.pg_class where relnamespace = $1::text::oid
    union all
    select 'attribute', count(*), coalesce(max(a.xmin::text::bigint), 0), coalesce(sum(a.xmin::text::bigint), 0)
      from pg_catalog.pg_attribute a join pg_catalog.pg_class c on c.oid = a.attrelid where c.relnamespace = $1::text::oid
    union all
    select 'attrdef', count(*), coalesce(max(d.xmin::text::bigint), 0), coalesce(sum(d.xmin::text::bigint), 0)
      from pg_catalog.pg_attrdef d join pg_catalog.pg_class c on c.oid = d.adrelid where c.relnamespace = $1::text::oid
    union all
    select 'constraint', count(*), coalesce(max(k.xmin::text::bigint), 0), coalesce(sum(k.xmin::text::bigint), 0)
      from pg_catalog.pg_constraint k where k.connamespace = $1::text::oid
    union all
    select 'index', count(*), coalesce(max(i.xmin::text::bigint), 0), coalesce(sum(i.xmin::text::bigint), 0)
      from pg_catalog.pg_index i join pg_catalog.pg_class c on c.oid = i.indrelid where c.relnamespace = $1::text::oid
    union all
    select 'proc', count(*), coalesce(max(xmin::text::bigint), 0), coalesce(sum(xmin::text::bigint), 0)
      from pg_catalog.pg_proc where pronamespace = $1::text::oid
    union all
    select 'type', count(*), coalesce(max(xmin::text::bigint), 0), coalesce(sum(xmin::text::bigint), 0)
      from pg_catalog.pg_type where typnamespace = $1::text::oid
    union all
    select 'enum', count(*), coalesce(max(e.xmin::text::bigint), 0), coalesce(sum(e.xmin::text::bigint), 0)
      from pg_catalog.pg_enum e join pg_catalog.pg_type t on t.oid = e.enumtypid where t.typnamespace = $1::text::oid
    union all
    select 'trigger', count(*), coalesce(max(g.xmin::text::bigint), 0), coalesce(sum(g.xmin::text::bigint), 0)
      from pg_catalog.pg_trigger g join pg_catalog.pg_class c on c.oid = g.tgrelid where c.relnamespace = $1::text::oid
    union all
    select 'rewrite', count(*), coalesce(max(r.xmin::text::bigint), 0), coalesce(sum(r.xmin::text::bigint), 0)
      from pg_catalog.pg_rewrite r join pg_catalog.pg_class c on c.oid = r.ev_class where c.relnamespace = $1::text::oid
    union all
    select 'policy', count(*), coalesce(max(p.xmin::text::bigint), 0), coalesce(sum(p.xmin::text::bigint), 0)
      from pg_catalog.pg_policy p join pg_catalog.pg_class c on c.oid = p.polrelid where c.relnamespace = $1::text::oid
    union all
    select 'collation', count(*), coalesce(max(xmin::text::bigint), 0), coalesce(sum(xmin::text::bigint), 0)
      from pg_catalog.pg_collation where collnamespace = $1::text::oid
    union all
    select 'operator', count(*), coalesce(max(xmin::text::bigint), 0), coalesce(sum(xmin::text::bigint), 0)
      from pg_catalog.pg_operator where oprnamespace = $1::text::oid
    union all
    select 'extension', count(*), coalesce(max(xmin::text::bigint), 0), coalesce(sum(xmin::text::bigint), 0)
      from pg_catalog.pg_extension where extnamespace = $1::text::oid
    union all
    select 'description', count(*), coalesce(max(d.xmin::text::bigint), 0), coalesce(sum(d.xmin::text::bigint), 0)
      from pg_catalog.pg_description d
     where (d.classoid = 1259 and d.objoid in (select oid from pg_catalog.pg_class where relnamespace = $1::text::oid))
        or (d.classoid = 1255 and d.objoid in (select oid from pg_catalog.pg_proc where pronamespace = $1::text::oid))
        or (d.classoid = 1247 and d.objoid in (select oid from pg_catalog.pg_type where typnamespace = $1::text::oid))
    union all
    select 'below', count(*),
           coalesce(max(greatest(i.xmin::text::bigint, x.xmin::text::bigint, xn.xmin::text::bigint)), 0),
           coalesce(sum(i.xmin::text::bigint + x.xmin::text::bigint + xn.xmin::text::bigint), 0)
      from below b
      join pg_catalog.pg_inherits i on i.inhparent = b.parent and i.inhrelid = b.child
      join pg_catalog.pg_class x on x.oid = b.child
      join pg_catalog.pg_namespace xn on xn.oid = x.relnamespace
) t
