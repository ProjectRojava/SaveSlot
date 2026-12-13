-- Object model, level 2. $1 = schema oid. relation oid, row-level security on, unlogged,
-- options (comma-joined `name=value`), tablespace when not the database default.
select c.oid::text, c.relrowsecurity::text, (c.relpersistence = 'u')::text,
       array_to_string(c.reloptions, ',')::text,
       (select s.spcname::text from pg_catalog.pg_tablespace s where s.oid = c.reltablespace),
       c.relforcerowsecurity::text
  from pg_catalog.pg_class c
 where c.relnamespace = $1::text::oid and c.relkind in ('r', 'p', 'v', 'm')
