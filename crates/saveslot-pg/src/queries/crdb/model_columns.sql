-- Object model, level 2 (CockroachDB: attishidden marks rowid and hash-shard columns). $1 = schema oid. Columns of every relation:
-- relation oid, attnum, name, type, not null, default/generation expression, identity, generated,
-- hidden, non-default collation.
select a.attrelid::text, a.attnum::text, a.attname::text,
       format_type(a.atttypid, a.atttypmod)::text,
       a.attnotnull::text,
       pg_get_expr(d.adbin, d.adrelid)::text,
       a.attidentity::text, a.attgenerated::text,
       a.attishidden::text,
       case when a.attcollation <> 0
            then (select co.collname::text from pg_catalog.pg_collation co where co.oid = a.attcollation and co.collname <> 'default')
       end
  from pg_catalog.pg_attribute a
  join pg_catalog.pg_class c on c.oid = a.attrelid
  left join pg_catalog.pg_attrdef d on d.adrelid = a.attrelid and d.adnum = a.attnum
 where c.relnamespace = $1::text::oid and c.relkind in ('r', 'p', 'v', 'm', 'f')
   and a.attnum > 0 and not a.attisdropped
 order by a.attrelid, a.attnum
