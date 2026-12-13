-- Object model (CockroachDB). $1 = schema oid. Relation dependencies: from catalog, from oid, to
-- catalog, to oid, type. CockroachDB's pg_depend uses virtual catalog oids, so classes are compared
-- through regclass; a view's dependencies are on its `_RETURN` rule, reported on the view. Targets
-- outside user schemas are skipped. The casts on the rule join are deliberate: without them
-- CockroachDB looks the rule up through a virtual index, which fails with "… is being added"
-- while any materialized view in the database is being built.
with k(cls, rule) as (select 'pg_catalog.pg_class'::regclass::oid, 'pg_catalog.pg_rewrite'::regclass::oid)
select distinct '1259', e.src::text, '1259', e.dst::text, e.deptype::text
  from (
    select d.objid as src, d.refobjid as dst, d.deptype
      from pg_catalog.pg_depend d, k
     where d.classid = k.cls and d.refclassid = k.cls
       and d.objid in (select oid from pg_catalog.pg_class where relnamespace = $1::text::oid)
    union
    select r.ev_class, d.refobjid, d.deptype
      from pg_catalog.pg_depend d, k, pg_catalog.pg_rewrite r
     where d.classid = k.rule and d.refclassid = k.cls and d.objid::int8 = r.oid::int8 and r.rulename = '_RETURN'
       and r.ev_class::int8 in (select oid::int8 from pg_catalog.pg_class where relnamespace = $1::text::oid)
  ) e
 where e.src <> e.dst
 order by 2, 4
