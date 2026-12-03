-- $1 = schema, $2 = relation (CockroachDB: attishidden marks rowid). ordinal, name, type, type oid, not null,
-- default/generation expr, identity, generated, hidden, comment, non-default collation, 1-based primary key position.
-- The primary key is looked up once (not per column): per-column subqueries are slow on CockroachDB's virtual catalog.
select a.attnum::text,
       a.attname::text,
       format_type(a.atttypid, a.atttypmod)::text,
       a.atttypid::int8::text,
       a.attnotnull::text,
       pg_get_expr(d.adbin, d.adrelid)::text,
       a.attidentity::text,
       a.attgenerated::text,
       a.attishidden::text,
       col_description(a.attrelid, a.attnum)::text,
       case when a.attcollation <> 0
            then (select co.collname::text from pg_catalog.pg_collation co where co.oid = a.attcollation and co.collname <> 'default')
       end,
       array_position(pk.keys, a.attnum::text)::text
from pg_catalog.pg_attribute a
left join pg_catalog.pg_attrdef d on d.adrelid = a.attrelid and d.adnum = a.attnum
left join (select string_to_array(i.indkey::text, ' ') as keys
             from pg_catalog.pg_index i
            where i.indrelid = (quote_ident($1) || '.' || quote_ident($2))::regclass::oid and i.indisprimary) pk on true
where a.attrelid = (quote_ident($1) || '.' || quote_ident($2))::regclass::oid and a.attnum > 0 and not a.attisdropped
order by a.attnum
