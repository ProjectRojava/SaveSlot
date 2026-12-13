-- Object model, level 2. $1 = schema oid. The parts of types and domains: kind, type oid,
-- position, text 1, text 2, flag. Enum labels, composite attributes (name, type), a range's
-- subtype, a domain's base (type, default, not null) and its checks (name, definition).
select 'e', e.enumtypid::text, row_number() over (partition by e.enumtypid order by e.enumsortorder)::text,
       e.enumlabel::text, null::text, null::text
  from pg_catalog.pg_enum e join pg_catalog.pg_type t on t.oid = e.enumtypid
 where t.typnamespace = $1::text::oid
union all
select 'c', t.oid::text, a.attnum::text, a.attname::text, format_type(a.atttypid, a.atttypmod), null::text
  from pg_catalog.pg_type t
  join pg_catalog.pg_class k on k.oid = t.typrelid and k.relkind = 'c'
  join pg_catalog.pg_attribute a on a.attrelid = k.oid and a.attnum > 0 and not a.attisdropped
 where t.typnamespace = $1::text::oid and t.typtype = 'c'
union all
select 'r', t.oid::text, '1', format_type(r.rngsubtype, null), null::text, null::text
  from pg_catalog.pg_type t join pg_catalog.pg_range r on r.rngtypid = t.oid
 where t.typnamespace = $1::text::oid
union all
select 'd', t.oid::text, '0', format_type(t.typbasetype, t.typtypmod), t.typdefault::text, t.typnotnull::text
  from pg_catalog.pg_type t
 where t.typnamespace = $1::text::oid and t.typtype = 'd'
union all
select 'k', k.contypid::text, row_number() over (partition by k.contypid order by k.conname)::text,
       k.conname::text, pg_get_constraintdef(k.oid), null::text
  from pg_catalog.pg_constraint k join pg_catalog.pg_type t on t.oid = k.contypid
 where t.typnamespace = $1::text::oid and k.contype = 'c'
 order by 2, 1, 3
