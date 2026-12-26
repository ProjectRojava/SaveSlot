-- Object model, level 2. $1 = schema oid. Every table below one of the schema's, at any depth and in
-- any schema: partitions, and tables that inherit (INHERITS). One row per link: parent schema,
-- parent table, child schema, child table. A table can inherit from several.
with recursive below(parent, child) as (
    select i.inhparent, i.inhrelid
      from pg_catalog.pg_class c join pg_catalog.pg_inherits i on i.inhparent = c.oid
     where c.relnamespace = $1::text::oid and c.relkind in ('r', 'p', 'f')
    union
    select i.inhparent, i.inhrelid
      from below b join pg_catalog.pg_inherits i on i.inhparent = b.child
)
select pn.nspname::text, p.relname::text, xn.nspname::text, x.relname::text
  from below b
  join pg_catalog.pg_class p on p.oid = b.parent
  join pg_catalog.pg_namespace pn on pn.oid = p.relnamespace
  join pg_catalog.pg_class x on x.oid = b.child
  join pg_catalog.pg_namespace xn on xn.oid = x.relnamespace
 order by 1, 2, 3, 4
