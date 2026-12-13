-- Object model, level 3 (CockroachDB). $1 = schema oid. Comments: catalog oid, object oid, sub-id,
-- text. pg_description is joined on the oid of the `pg_class` catalog (a virtual oid here) because
-- other virtual catalogs reuse low object oids; obj_description()/col_description() per row cost
-- ~10 ms each on CockroachDB.
select '1259', d.objoid::text, d.objsubid::text, d.description::text
  from pg_catalog.pg_description d
 where d.classoid = 'pg_catalog.pg_class'::regclass::oid
   and d.objoid in (select c.oid from pg_catalog.pg_class c where c.relnamespace = $1::text::oid)
union all
select '1255', d.objoid::text, d.objsubid::text, d.description::text
  from pg_catalog.pg_description d
 where d.classoid = 'pg_catalog.pg_proc'::regclass::oid
   and d.objoid in (select p.oid from pg_catalog.pg_proc p where p.pronamespace = $1::text::oid)
