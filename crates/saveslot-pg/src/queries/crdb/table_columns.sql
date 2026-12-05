-- $1 = schema name, $2 = table name. `attishidden` marks CockroachDB's hidden `rowid`.
-- pk_position is the 1-based position in the primary key, or null.
select a.attname::text                                         as name,
       format_type(a.atttypid, a.atttypmod)::text              as type_name,
       a.atttypid::int8::text                                  as type_oid,
       a.attishidden::text                                        as hidden,
       (select array_position(string_to_array(i.indkey::text, ' '), a.attnum::text)::text
          from pg_catalog.pg_index i
         where i.indrelid = c.oid and i.indisprimary)          as pk_position,
       a.attnotnull::text                                      as not_null
from pg_catalog.pg_attribute a
join pg_catalog.pg_class c on c.oid = a.attrelid
join pg_catalog.pg_namespace n on n.oid = c.relnamespace
where n.nspname = $1 and c.relname = $2
  and a.attnum > 0 and not a.attisdropped
order by a.attnum
