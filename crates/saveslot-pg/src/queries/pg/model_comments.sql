-- Object model, level 3. $1 = schema oid. Comments: catalog oid, object oid, sub-id (column
-- number, 0 for the object), text.
select d.classoid::text, d.objoid::text, d.objsubid::text, d.description::text
  from pg_catalog.pg_description d
 where (d.classoid = 1259 and d.objoid in (select oid from pg_catalog.pg_class where relnamespace = $1::text::oid))
    or (d.classoid = 1255 and d.objoid in (select oid from pg_catalog.pg_proc where pronamespace = $1::text::oid))
    or (d.classoid = 1247 and d.objoid in (select oid from pg_catalog.pg_type where typnamespace = $1::text::oid))
    or (d.classoid = 2620 and d.objoid in (select g.oid from pg_catalog.pg_trigger g join pg_catalog.pg_class c on c.oid = g.tgrelid where c.relnamespace = $1::text::oid))
    or (d.classoid = 3456 and d.objoid in (select oid from pg_catalog.pg_collation where collnamespace = $1::text::oid))
    or (d.classoid = 2617 and d.objoid in (select oid from pg_catalog.pg_operator where oprnamespace = $1::text::oid))
    or (d.classoid = 3256 and d.objoid in (select p.oid from pg_catalog.pg_policy p join pg_catalog.pg_class c on c.oid = p.polrelid where c.relnamespace = $1::text::oid))
    or (d.classoid = 2618 and d.objoid in (select r.oid from pg_catalog.pg_rewrite r join pg_catalog.pg_class c on c.oid = r.ev_class where c.relnamespace = $1::text::oid))
    or (d.classoid = 3079 and d.objoid in (select oid from pg_catalog.pg_extension where extnamespace = $1::text::oid))
