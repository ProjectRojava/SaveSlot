select n.nspname::text as name, pg_get_userbyid(n.nspowner)::text as owner
from pg_catalog.pg_namespace n
order by n.nspname
