-- Object model, level 2. $1 = schema oid. relation oid, row-level security on, unlogged,
-- options (comma-joined `name=value`).
select c.oid::text, c.relrowsecurity::text, (c.relpersistence = 'u')::text,
       array_to_string(c.reloptions, ',')::text
  from pg_catalog.pg_class c
 where c.relnamespace = $1::text::oid and c.relkind in ('r', 'p', 'v', 'm')
