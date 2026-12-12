-- Object model, level 2. $1 = schema oid. Sequences: oid, type, start, increment, minimum,
-- maximum, cache, cycle, then the owning schema, table and column (empty when not owned).
-- CockroachDB reports int8 and cache 1 for every sequence; the model corrects those from
-- SHOW CREATE at level 3.
select c.oid::text, format_type(s.seqtypid, null)::text, s.seqstart::text, s.seqincrement::text,
       s.seqmin::text, s.seqmax::text, s.seqcache::text, s.seqcycle::text,
       tn.nspname::text, t.relname::text, a.attname::text
  from pg_catalog.pg_class c
  join pg_catalog.pg_sequence s on s.seqrelid = c.oid
  -- CockroachDB numbers its catalogs differently, so pg_class is looked up rather than 1259.
  left join pg_catalog.pg_depend d on d.classid = 'pg_catalog.pg_class'::regclass::oid and d.objid = c.oid
                                  and d.refclassid = d.classid and d.refobjsubid > 0 and d.deptype in ('a', 'i')
  left join pg_catalog.pg_class t on t.oid = d.refobjid
  left join pg_catalog.pg_namespace tn on tn.oid = t.relnamespace
  left join pg_catalog.pg_attribute a on a.attrelid = d.refobjid and a.attnum = d.refobjsubid
 where c.relnamespace = $1::text::oid and c.relkind = 'S'
