-- Object model, level 2/3. $1 = schema oid, $2 = 'true' to include sources. Routines: oid,
-- arguments, result, language, full definition (not for aggregates, which have none).
select p.oid::text, pg_get_function_arguments(p.oid)::text,
       case when p.prokind in ('f', 'w', 'a') then pg_get_function_result(p.oid)::text end,
       l.lanname::text,
       case when $2 = 'true' and p.prokind <> 'a' then pg_get_functiondef(p.oid)::text end,
       oidvectortypes(p.proargtypes)::text
  from pg_catalog.pg_proc p
  join pg_catalog.pg_language l on l.oid = p.prolang
 where p.pronamespace = $1::text::oid and p.prokind in ('f', 'p', 'a', 'w')
