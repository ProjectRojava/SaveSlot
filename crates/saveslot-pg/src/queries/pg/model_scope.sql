-- The table form's narrowed read (ADR-072). $1 = the table, quoted and schema-qualified. The
-- relations of the table's schema that a change to it can touch: the table, the views that read
-- it (and the views over those), the sequences it owns, its partitions and the tables whose
-- foreign keys point at it. Every lookup goes by oid, which CockroachDB serves without building
-- its catalog for the whole database. The casts on the rule join are those of
-- model_dependencies.sql (CockroachDB, while a materialized view is being built).
with recursive
  k(cls, rule) as (select 'pg_catalog.pg_class'::regclass::oid, 'pg_catalog.pg_rewrite'::regclass::oid),
  t(oid, ns) as (
    select c.oid, c.relnamespace from pg_catalog.pg_class c where c.oid = $1::text::regclass::oid
  ),
  views(oid) as (
    select oid from t
    union
    select r.ev_class
      from views v, k, pg_catalog.pg_depend d, pg_catalog.pg_rewrite r
     where d.refclassid = k.cls and d.refobjid = v.oid and d.classid = k.rule
       and d.objid::int8 = r.oid::int8 and r.rulename = '_RETURN'
  ),
  found(oid) as (
    select oid from views
    union
    select d.objid from pg_catalog.pg_depend d, k, t
     where d.classid = k.cls and d.refclassid = k.cls and d.refobjid = t.oid and d.deptype in ('a', 'i')
    union
    select i.inhrelid from pg_catalog.pg_inherits i, t where i.inhparent = t.oid
    union
    select c.conrelid from pg_catalog.pg_constraint c, t where c.confrelid = t.oid and c.contype = 'f'
  )
select c.oid::text
  from found f
  join pg_catalog.pg_class c on c.oid = f.oid
  join t on c.relnamespace = t.ns
 where c.relkind in ('r', 'p', 'v', 'm', 'f', 'S')
 order by 1
